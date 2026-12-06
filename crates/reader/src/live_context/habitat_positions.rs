//! Read the current world's Habitat transforms through Mass chunk building definitions.
use super::{
    BUILD, Resident, bytes, entity_position, pointer, stable_payload, strong_stamp, u32_at, u64_at,
};
use anyhow::{Context, Result, ensure};
use jmap_dumper::mem::Ctx;
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

const DESCRIPTOR_SIZE: usize = 144;

pub(in crate::live_context) struct HabitatCandidates {
    directory: [u8; 16],
    rows: Vec<u8>,
    archetypes: HashSet<u64>,
    checked: Instant,
}

impl Resident {
    pub(in crate::live_context) async fn live_habitat_positions(
        &self,
        candidates: &mut Option<HabitatCandidates>,
    ) -> Result<Vec<[f64; 2]>> {
        ensure!(self.record.identity.executable_sha256 == BUILD);
        let binding =
            self.record.core_positions.as_ref().context("Habitat position binding unavailable")?;
        let ctx = &self.ctx;
        let mass = strong_stamp(ctx, binding.mass.address).await?;
        let transform = strong_stamp(ctx, binding.transform.address).await?;
        ensure!(
            mass.basic == binding.mass
                && transform.basic == binding.transform
                && ctx.read::<u64>(binding.mass.address + 32).await? == self.world_address()
        );
        let ty = binding.transform.address;
        let alignment: u16 = ctx.read(ty + 0x5c).await?;
        ensure!(
            ctx.read::<u32>(ty + 0x58).await? == 96
                && alignment.is_power_of_two()
                && alignment <= 256
        );
        let stride = 96u64.next_multiple_of(u64::from(alignment));
        let manager_slot = binding.mass.address + 0x38;
        let manager: u64 = ctx.read(manager_slot).await?;
        let storage = pointer(manager)? + 0x20;
        let pages = bytes::<24>(ctx, storage + 0x10).await?;
        let page_size = u32_at(&pages, 0);
        let page_count = u32_at(&pages, 4);
        ensure!(page_size.is_power_of_two() && page_size <= 1_048_576 && page_count <= 4096);
        let page_table = pointer(u64_at(&pages, 16))?;

        // This directory holds shared archetype pointers. Chunk headers are enough to
        // identify the Habitat types, so only Habitat entity rows need to be read.
        let directory_slot = manager + 0x110;
        let (directory, archetypes) = array::<16>(ctx, directory_slot, 4096).await?;
        // The directory can stay unchanged when a new Habitat occupies an existing chunk.
        // Periodically rediscover candidates even when its pointer and rows still match.
        let warm = candidates.as_ref().filter(|hints| {
            hints.checked.elapsed() < Duration::from_secs(5)
                && hints.directory == directory
                && hints.rows == archetypes
        });
        let mut matched_archetypes = HashSet::new();
        let mut chunks_left = 16_384;
        let mut kinds = HashMap::new();
        let mut definitions = HashMap::new();
        let mut handles = HashSet::new();
        let mut positions = Vec::new();
        for entry in archetypes.as_chunks::<16>().0 {
            let archetype = pointer(u64_at(entry, 0))?;
            if warm.is_some_and(|hints| !hints.archetypes.contains(&archetype)) {
                continue;
            }
            let chunk_slot = archetype + 0x1c0;
            let (chunk_header, rows) =
                array::<DESCRIPTOR_SIZE>(ctx, chunk_slot, chunks_left).await?;
            chunks_left -= rows.len() / DESCRIPTOR_SIZE;
            let chunk_table = u64_at(&chunk_header, 0);
            let mut matched = false;
            for (index, descriptor) in rows.as_chunks::<DESCRIPTOR_SIZE>().0.iter().enumerate() {
                let count = u32_at(descriptor, 16);
                if count == 0 {
                    continue;
                }
                let at = chunk_table + (index * DESCRIPTOR_SIZE) as u64;
                let (shared_header, shared) = array::<16>(ctx, at + 112, 64).await?;
                let mut selected = None;
                for value in shared.as_chunks::<16>().0 {
                    let holder = pointer(u64_at(value, 0))?;
                    let habitat = if let Some(&habitat) = definitions.get(&holder) {
                        habitat
                    } else {
                        let habitat = is_habitat(ctx, holder, &mut kinds).await?;
                        definitions.insert(holder, habitat);
                        habitat
                    };
                    if habitat {
                        selected = Some(holder);
                        break;
                    }
                }
                let Some(holder) = selected else {
                    continue;
                };
                matched = true;
                let capacity: u32 = ctx.read(archetype + 0x2a8).await?;
                ensure!(
                    count <= capacity && count <= 1024 && positions.len() + count as usize <= 4096
                );
                let data = pointer(u64_at(descriptor, 0))?;
                let mut raw = vec![0; count as usize * 8];
                ctx.read_buf(data, &mut raw).await?;
                for handle in raw.as_chunks::<8>().0 {
                    let handle = u64::from_le_bytes(*handle);
                    ensure!(handles.insert(handle), "Duplicate Habitat entity");
                    let point =
                        entity_position(ctx, page_table, page_size, page_count, handle, ty, stride)
                            .await?;
                    // The map's marker format stores binary32 coordinates.
                    positions.push(point.map(|v| f64::from(v as f32)));
                }
                stable_payload(ctx, data, &raw).await?;
                stable_payload(ctx, u64_at(&shared_header, 0), &shared).await?;
                ensure!(
                    bytes::<DESCRIPTOR_SIZE>(ctx, at).await? == *descriptor
                        && is_habitat(ctx, holder, &mut kinds).await?,
                    "Habitat chunk changed during sampling"
                );
            }
            if matched {
                matched_archetypes.insert(archetype);
                ensure!(bytes::<16>(ctx, chunk_slot).await? == chunk_header);
            }
        }
        stable_payload(ctx, u64_at(&directory, 0), &archetypes).await?;
        ensure!(
            bytes::<16>(ctx, directory_slot).await? == directory
                && bytes::<24>(ctx, storage + 0x10).await? == pages
                && ctx.read::<u64>(manager_slot).await? == manager
                && strong_stamp(ctx, binding.mass.address).await? == mass
                && strong_stamp(ctx, ty).await? == transform
                && ctx.read::<u64>(binding.mass.address + 32).await? == self.world_address(),
            "Habitat directory changed during sampling"
        );
        if warm.is_none() {
            *candidates = Some(HabitatCandidates {
                directory,
                rows: archetypes,
                archetypes: matched_archetypes,
                checked: Instant::now(),
            });
        }
        Ok(positions)
    }
}

pub(in crate::live_context) async fn array<const N: usize>(
    ctx: &Ctx,
    slot: u64,
    limit: usize,
) -> Result<([u8; 16], Vec<u8>)> {
    let header = bytes::<16>(ctx, slot).await?;
    let count = u32_at(&header, 8) as usize;
    let capacity = u32_at(&header, 12) as usize;
    ensure!(count <= limit && (count..=32_768).contains(&capacity), "Habitat storage bounds");
    let mut rows = vec![0; count * N];
    if !rows.is_empty() {
        ctx.read_buf(pointer(u64_at(&header, 0))?, &mut rows).await?;
    }
    Ok((header, rows))
}

async fn is_habitat(ctx: &Ctx, holder: u64, kinds: &mut HashMap<u64, Option<u16>>) -> Result<bool> {
    let ty: u64 = ctx.read(holder).await?;
    let alignment = if let Some(&alignment) = kinds.get(&ty) {
        alignment
    } else {
        let alignment =
            if crate::path(ctx, pointer(ty)?).await? == "/Script/Chimera.CrBuildingParameters" {
                let alignment: u16 = ctx.read(ty + 0x5c).await?;
                ensure!(
                    ctx.read::<u32>(ty + 0x58).await? == 24
                        && alignment.is_power_of_two()
                        && alignment <= 256
                );
                Some(alignment)
            } else {
                None
            };
        kinds.insert(ty, alignment);
        alignment
    };
    let Some(alignment) = alignment else {
        return Ok(false);
    };
    let slot = (holder + 8).next_multiple_of(u64::from(alignment));
    let placement: u64 = ctx.read(slot).await?;
    if placement == 0 {
        return Ok(false);
    }
    let definition = match ctx.read::<u32>(pointer(placement)? + 384).await? {
        213 => "/Game/Chimera/Buildings/Modular/Habitats/HabitatBig/BD_HabitatBig.BD_HabitatBig",
        214 => {
            "/Game/Chimera/Buildings/Modular/Habitats/HabitatSmall/BD_HabitatSmall.BD_HabitatSmall"
        }
        _ => return Ok(false),
    };
    let proof = strong_stamp(ctx, placement).await?;
    ensure!(
        crate::path(ctx, placement).await? == definition
            && ctx.read::<u8>(placement + 736).await? == 1
            && strong_stamp(ctx, placement).await? == proof
            && ctx.read::<u64>(slot).await? == placement
    );
    Ok(true)
}
