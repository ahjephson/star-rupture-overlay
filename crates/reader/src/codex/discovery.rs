//! On-demand discovery reads rooted at the local player.
use super::{
    field,
    live::{Array, Reference},
};
use anyhow::{Context, Result, ensure};
use jmap::EClassCastFlags as K;
use jmap_dumper::{
    containers::{FName, FScriptMap},
    mem::{Ctx, Ptr},
    objects::{ZArrayProperty, ZMapProperty, ZStructProperty},
};

pub(super) async fn mined_ignitium(ctx: &Ctx, controller: u64) -> Result<bool> {
    let pawn = Reference::bind(ctx, controller, "Pawn").await?;
    let owner = Reference::bind(ctx, pawn.target(), "Controller").await?;
    ensure!(owner.target() == controller, "Codex discovery player identity");
    let holder = Reference::bind(ctx, pawn.target(), "ContextualPropertiesHolderComponent").await?;
    let property = field(ctx, holder.target.0.class, "ExecutedContextualEventsData").await?;
    ensure!(
        property.zfield().cast_flags().await?.contains(K::CASTCLASS_FArrayProperty)
            && property.element_size().read().await? == 16,
        "Codex discovery event array layout"
    );
    let inner = property.cast::<ZArrayProperty>().inner().read().await?;
    ensure!(
        inner.zfield().cast_flags().await?.contains(K::CASTCLASS_FStructProperty),
        "Codex discovery event row type"
    );
    let stride = usize::try_from(inner.element_size().read().await?)?;
    ensure!((16..=512).contains(&stride), "Codex discovery event row width");
    let rows = Array {
        address: holder.target() + u64::try_from(property.offset_internal().read().await?)?,
        stride,
        object_offset: 0,
    };
    let info = inner.cast::<ZStructProperty>().struct_().read().await?;
    let event = field(ctx, info.address(), "EventName").await?;
    let values = field(ctx, info.address(), "ContextValuesAmounts").await?;
    ensure!(
        event.zfield().cast_flags().await?.contains(K::CASTCLASS_FNameProperty)
            && values.zfield().cast_flags().await?.contains(K::CASTCLASS_FMapProperty),
        "Codex discovery event fields"
    );
    let event_at = usize::try_from(event.offset_internal().read().await?)?;
    let values_at = usize::try_from(values.offset_internal().read().await?)?;
    ensure!(
        event_at + usize::try_from(event.element_size().read().await?)? <= stride
            && values_at + usize::try_from(values.element_size().read().await?)? <= stride,
        "Codex discovery event field bounds"
    );
    let (data, header, snapshot) = rows.bytes(ctx).await?;
    let mut count = None;
    for i in 0..snapshot.len() / stride {
        let row = data + (i * stride) as u64;
        let name = Ptr::<FName>::new(row + event_at as u64, ctx.clone())?.read().await?;
        if name == "OnPickupViaHarvester" {
            ensure!(count.is_none(), "Duplicate Codex harvester event");
            count = Some(ignitium_count(ctx, row + values_at as u64, &values.cast()).await?);
        }
    }
    ensure!(
        rows.bytes(ctx).await? == (data, header, snapshot),
        "Codex discovery event rows changed"
    );
    for link in [&pawn, &owner, &holder] {
        link.check(ctx).await?;
    }
    Ok(count.unwrap_or_default() > 0)
}

async fn ignitium_count(ctx: &Ctx, address: u64, field: &Ptr<ZMapProperty>) -> Result<i32> {
    let key = field.key_prop().read().await?;
    let value = field.value_prop().read().await?;
    ensure!(
        key.zfield().cast_flags().await?.contains(K::CASTCLASS_FNameProperty)
            && value.zfield().cast_flags().await?.contains(K::CASTCLASS_FIntProperty)
            && value.element_size().read().await? == 4,
        "Codex discovery counter types"
    );
    let layout = field.map_layout();
    let stride = usize::try_from(layout.set_layout().size().read().await?)?;
    let value_at = usize::try_from(layout.value_offset().read().await?)?;
    ensure!(
        (8..=128).contains(&stride)
            && usize::try_from(key.element_size().read().await?)? <= value_at
            && value_at + 4 <= stride,
        "Codex discovery counter layout"
    );
    let sparse = Ptr::<FScriptMap>::new(address, ctx.clone())?.pairs().elements();
    let max = sparse.get_max_index().await?;
    ensure!(max <= 512, "Codex discovery counters bound");
    if max == 0 {
        return Ok(0);
    }
    let data = sparse.data().data().read().await?.context("Codex discovery counter allocation")?;
    ensure!((0x10000..0x800000000000).contains(&data.address()), "Codex discovery counter pointer");
    let read = || async {
        let mut count = None;
        for i in 0..max {
            if sparse.is_valid_index(i).await? {
                let pair = data.address() + (i * stride) as u64;
                if Ptr::<FName>::new(pair, ctx.clone())?.read().await? == "FirewaveOre" {
                    let amount: i32 = ctx.read(pair + value_at as u64).await?;
                    ensure!(count.is_none() && amount >= 0, "Codex Ignitium counter");
                    count = Some(amount);
                }
            }
        }
        Ok::<_, anyhow::Error>(count)
    };
    let count = read().await?;
    ensure!(
        sparse.get_max_index().await? == max
            && sparse
                .data()
                .data()
                .read()
                .await?
                .is_some_and(|current| current.address() == data.address())
            && read().await? == count,
        "Codex discovery counters changed"
    );
    Ok(count.unwrap_or_default())
}
