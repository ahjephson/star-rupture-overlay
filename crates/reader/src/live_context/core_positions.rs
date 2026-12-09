//! Update 3 Base Core coordinates from current-world Mass entities.
use super::{Resident, bytes, stable_payload, strong_stamp, u32_at, u64_at, valid};
use anyhow::{Context, Result, ensure};
use jmap_dumper::{
    containers::FScriptMap,
    mem::{Ctx, Ptr},
};
use std::collections::BTreeSet;

impl Resident {
    pub(in crate::live_context) async fn live_core_positions(&self) -> Result<Vec<[f64; 2]>> {
        let binding =
            self.record.core_positions.as_ref().context("Core position binding unavailable")?;
        let ctx = &self.ctx;
        let world = self.world_address();
        let mass = strong_stamp(ctx, binding.mass.address).await?;
        let persistent = strong_stamp(ctx, binding.persistent.address).await?;
        let transform = strong_stamp(ctx, binding.transform.address).await?;
        ensure!(
            mass.basic == binding.mass
                && persistent.basic == binding.persistent
                && transform.basic == binding.transform
                && ctx.read::<u64>(binding.mass.address + 32).await? == world
                && ctx.read::<u64>(binding.persistent.address + 32).await? == world,
            "Core position binding changed"
        );
        let ty = binding.transform.address;
        let align: u16 = ctx.read(ty + 0x5c).await?;
        ensure!(ctx.read::<u32>(ty + 0x58).await? == 96 && align.is_power_of_two() && align <= 256);
        let stride = 96u64.next_multiple_of(u64::from(align));
        let manager_slot = binding.mass.address + 0x38;
        let manager: u64 = ctx.read(manager_slot).await?;
        let storage = pointer(manager)? + 0x20;
        let pages = bytes::<24>(ctx, storage + 0x10).await?;
        let page_size = u32_at(&pages, 0);
        let page_count = u32_at(&pages, 4);
        ensure!(page_size.is_power_of_two() && page_size <= 1_048_576 && page_count <= 4096);
        let page_table = pointer(u64_at(&pages, 16))?;

        let helper_slot = self.state
            + self.record.offset("Chimera.CrGameStateBase", "BaseCoreReplicationHelper")?;
        let helper: u64 = ctx.read(helper_slot).await?;
        let allocation = strong_stamp(ctx, helper).await?;
        ensure!(
            crate::path(ctx, allocation.basic.class).await?
                == "/Script/Chimera.CrBaseCoreReplicationHelper"
        );
        let container = helper
            + self.record.offset("Chimera.CrBaseCoreReplicationHelper", "BaseCoreDataContainer")?;
        let header = bytes::<24>(ctx, container + 264).await?;
        let count = u32_at(&header, 8);
        let capacity = u32_at(&header, 12);
        ensure!(
            count <= 256 && (count..=4096).contains(&capacity) && u64_at(&header, 16) == helper
        );
        let mut rows = vec![0; count as usize * 80];
        let row_ptr = u64_at(&header, 0);
        if !rows.is_empty() {
            ctx.read_buf(pointer(row_ptr)?, &mut rows).await?;
        }

        let ids = binding.persistent.address + 48;
        let mut seen = BTreeSet::new();
        let mut positions = Vec::with_capacity(count as usize);
        for row in rows.as_chunks::<80>().0 {
            let id = u32_at(row, 24);
            ensure!(id != 0 && id != u32::MAX && seen.insert(id), "Invalid Core ID");
            let entry = lookup::<32>(ctx, ids, &id.to_le_bytes(), id).await?;
            let handle = u64_at(&entry, 16);
            let point =
                entity_position(ctx, page_table, page_size, page_count, handle, ty, stride).await?;
            ensure!(lookup::<32>(ctx, ids, &id.to_le_bytes(), id).await? == entry);
            positions.push(point);
        }
        stable_payload(ctx, row_ptr, &rows).await?;
        ensure!(
            bytes::<24>(ctx, container + 264).await? == header
                && ctx.read::<u64>(helper_slot).await? == helper
                && strong_stamp(ctx, helper).await? == allocation
                && bytes::<24>(ctx, storage + 0x10).await? == pages
                && ctx.read::<u64>(manager_slot).await? == manager
                && strong_stamp(ctx, binding.mass.address).await? == mass
                && strong_stamp(ctx, binding.persistent.address).await? == persistent
                && strong_stamp(ctx, ty).await? == transform
                && ctx.read::<u64>(binding.mass.address + 32).await? == world
                && ctx.read::<u64>(binding.persistent.address + 32).await? == world,
            "Core allocations changed during sampling"
        );
        Ok(positions)
    }
}

pub(in crate::live_context) async fn entity_position(
    ctx: &Ctx,
    pages: u64,
    page_size: u32,
    page_count: u32,
    handle: u64,
    ty: u64,
    stride: u64,
) -> Result<[f64; 2]> {
    let index = handle as u32;
    let serial = (handle >> 32) as u32;
    ensure!(index > 0 && (1..=0x3fffffff).contains(&serial) && index / page_size < page_count);
    let page_slot = pages + u64::from(index / page_size) * 8;
    let page: u64 = ctx.read(page_slot).await?;
    let entity = pointer(page)? + u64::from(index % page_size) * 24;
    let allocation = bytes::<24>(ctx, entity).await?;
    ensure!(u32_at(&allocation, 16) & 0x3fffffff == serial, "Core entity serial changed");
    let archetype = pointer(u64_at(&allocation, 0))?;
    let key = index.to_le_bytes();
    let entry = lookup::<16>(ctx, archetype + 0x1d0, &key, index).await?;
    let linear = u32_at(&entry, 4);
    let chunks = bytes::<16>(ctx, archetype + 0x1c0).await?;
    let capacity: u32 = ctx.read(archetype + 0x2a8).await?;
    let chunk_count = u32_at(&chunks, 8);
    ensure!(
        (1..=1_048_576).contains(&capacity)
            && (1..=65_536).contains(&chunk_count)
            && linear / capacity < chunk_count
    );
    let descriptor = pointer(u64_at(&chunks, 0))? + u64::from(linear / capacity) * 144;
    let data: u64 = ctx.read(descriptor).await?;

    // The archetype stores the per-type column offset, followed by rows at the aligned stride.
    let fragment =
        lookup::<24>(ctx, archetype + 0x220, &ty.to_le_bytes(), pointer_hash(ty)).await?;
    let slot = u32_at(&fragment, 8);
    let configs = bytes::<16>(ctx, archetype + 0x1b0).await?;
    let count = u32_at(&configs, 8);
    ensure!(count <= 512 && slot < count);
    let config_base = match u64_at(&configs, 0) {
        0 => archetype + 0xb0,
        heap => pointer(heap)?,
    };
    let at = config_base + u64::from(slot) * 16;
    let column = bytes::<16>(ctx, at).await?;
    let offset = u32_at(&column, 8);
    ensure!(u64_at(&column, 0) == ty && offset <= 16 * 1024 * 1024);
    let position = pointer(data)? + u64::from(offset) + u64::from(linear % capacity) * stride + 32;
    let value = bytes::<16>(ctx, position).await?;
    let point = [0, 8].map(|i| f64::from_bits(u64_at(&value, i)));
    ensure!(valid(point));
    ensure!(
        bytes::<16>(ctx, position).await? == value
            && bytes::<16>(ctx, at).await? == column
            && bytes::<16>(ctx, archetype + 0x1b0).await? == configs
            && lookup::<16>(ctx, archetype + 0x1d0, &key, index).await? == entry
            && ctx.read::<u64>(descriptor).await? == data
            && bytes::<16>(ctx, archetype + 0x1c0).await? == chunks
            && ctx.read::<u32>(archetype + 0x2a8).await? == capacity
            && bytes::<24>(ctx, entity).await? == allocation
            && ctx.read::<u64>(page_slot).await? == page,
        "Core transform storage changed"
    );
    Ok(point)
}

pub(in crate::live_context) fn pointer(value: u64) -> Result<u64> {
    ensure!(
        (0x10000..0x800000000000).contains(&value) && value.is_multiple_of(8),
        "Invalid Core storage pointer"
    );
    Ok(value)
}

fn pointer_hash(pointer: u64) -> u32 {
    let x = (pointer >> 4) as u32;
    let x = (x ^ (x >> 16)).wrapping_mul(0x85ebca6b);
    let x = (x ^ (x >> 13)).wrapping_mul(0xc2b2ae35);
    x ^ (x >> 16)
}

/// Follow one native hash bucket and verify the sparse allocation and matching entry.
pub(in crate::live_context) async fn lookup<const N: usize>(
    ctx: &Ctx,
    map: u64,
    key: &[u8],
    hash: u32,
) -> Result<[u8; N]> {
    let header = bytes::<80>(ctx, map).await?;
    let count = u32_at(&header, 8);
    let capacity = u32_at(&header, 12);
    let buckets = u32_at(&header, 72);
    // The lookup follows at most 64 entries even when a large world has millions of IDs.
    ensure!(
        (count..=i32::MAX as u32).contains(&capacity)
            && buckets.is_power_of_two()
            && buckets <= i32::MAX as u32
            && u32_at(&header, 40) == count
            && (u64_at(&header, 32) != 0 || count <= 128),
        "Invalid sparse map metadata"
    );
    let bucket_array = match u64_at(&header, 64) {
        0 => {
            ensure!(buckets == 1);
            map + 56
        }
        heap => pointer(heap)?,
    };
    let bucket = bucket_array + u64::from(hash & (buckets - 1)) * 4;
    ensure!(bucket + 4 <= 0x800000000000);
    let head: u32 = ctx.read(bucket).await?;
    let sparse = Ptr::<FScriptMap>::new(map, ctx.clone())?.pairs().elements();
    let rows = pointer(u64_at(&header, 0))?;
    let mut index = head;
    for _ in 0..64 {
        ensure!(
            index < count && sparse.is_valid_index(index as usize).await?,
            "Core map entry unavailable"
        );
        let at = rows + u64::from(index) * N as u64;
        ensure!(at + N as u64 <= 0x800000000000);
        let mut entry = bytes::<N>(ctx, at).await?;
        if &entry[..key.len()] == key {
            let after = bytes::<80>(ctx, map).await?;
            // Other entries can change the bucket chain and counters. Check the
            // original allocation and this slot's key and value instead.
            ensure!(
                u64_at(&after, 0) == rows
                    && index < u32_at(&after, 8)
                    && sparse.is_valid_index(index as usize).await?
                    && bytes::<N>(ctx, at).await?[..N - 8] == entry[..N - 8],
                "Core map entry changed"
            );
            entry[N - 8..].fill(0);
            return Ok(entry);
        }
        index = u32_at(&entry, N - 8);
    }
    anyhow::bail!("Core map chain budget exceeded")
}

#[path = "habitat_positions.rs"]
mod habitat_positions;
pub(in crate::live_context) use habitat_positions::{HabitatCandidates, array};
