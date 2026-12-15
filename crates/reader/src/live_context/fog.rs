//! Local-player fog raster for the supported StarRupture Update 3 layouts.
use super::{Resident, strong_stamp};
use crate::{RuntimeCache, path, platform};
use anyhow::{Context, Result, ensure};
use jmap_dumper::mem::Ctx;
use starrupture_observation_model::compass::{FOG_MAP_TILES, FOG_TILE_SIDE, FogMask};

const ARRAY_HEADER: usize = 16;
const TILE_BYTES: usize = FOG_TILE_SIDE * FOG_TILE_SIDE;
const TILE_COUNT: usize = FOG_MAP_TILES * FOG_MAP_TILES;

async fn read<const N: usize>(ctx: &Ctx, address: u64) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    ctx.read_buf(address, &mut bytes).await?;
    Ok(bytes)
}

fn array(header: &[u8], count: usize, max_capacity: usize) -> Result<u64> {
    let address = u64::from_le_bytes(header[..8].try_into()?);
    let length = i32::from_le_bytes(header[8..12].try_into()?);
    let capacity = i32::from_le_bytes(header[12..].try_into()?);
    ensure!(
        address != 0
            && length as usize == count
            && (count..=max_capacity).contains(&(capacity as usize)),
        "Fog array shape changed"
    );
    Ok(address)
}

impl Resident {
    pub(crate) async fn fog_snapshot(
        &self,
        process: &platform::Process,
        base: &RuntimeCache,
        world: [f64; 2],
        wide: bool,
    ) -> Result<FogMask> {
        self.guard(process, base).await?;
        let fog = self.read_fog(base, world, wide).await?;
        self.guard(process, base).await?;
        Ok(fog)
    }

    async fn read_fog(&self, base: &RuntimeCache, world: [f64; 2], wide: bool) -> Result<FogMask> {
        let ctx = &self.ctx;
        let main = base.controller.address + self.bindings.fields.main_character;
        let possessed = base.controller.address + base.fields.character;
        let character: u64 = ctx.read(main).await?;
        ensure!(character != 0 && ctx.read::<u64>(possessed).await? == character);
        let owner = strong_stamp(ctx, character).await?;
        let slot = character
            + self.record.offset("Chimera.CrCharacterPlayerBase", "PlayerMapMenuDataComponent")?;
        let component: u64 = ctx.read(slot).await?;
        let identity = strong_stamp(ctx, component).await?;
        ensure!(
            ctx.read::<u64>(component + 32).await? == character
                && path(ctx, identity.basic.class).await?
                    == "/Script/Chimera.CrPlayerMapMenuDataComponent",
            "Fog component ownership changed"
        );
        let mut fog =
            FogMask::for_minimap(world, wide).context("Fog position outside the supported map")?;
        // The private decoded table follows the reflected encoded array. The
        // nested array and tile dimensions are corroborated before using it.
        let encoded =
            self.record.offset("Chimera.CrPlayerMapMenuDataComponent", "EncodedFogOfWar")?;
        let size = jmap_dumper::mem::Ptr::<jmap_dumper::objects::UStruct>::new(
            identity.basic.class,
            ctx.clone(),
        )?
        .properties_size()
        .read()
        .await?;
        ensure!(
            i64::from(size) >= (encoded + (2 * ARRAY_HEADER) as u64) as i64,
            "Decoded fog field outside player component"
        );
        let location = component + encoded + ARRAY_HEADER as u64;
        let header = read::<ARRAY_HEADER>(ctx, location).await?;
        let table = array(&header, TILE_COUNT, 128)?;
        let rows = read::<{ ARRAY_HEADER * TILE_COUNT }>(ctx, table).await?;
        let mut pixels = [0; TILE_BYTES];
        let mut repeated = [0; TILE_BYTES];
        for [x, y] in fog.tiles() {
            let index = (y * FOG_MAP_TILES + x) * ARRAY_HEADER;
            let data = array(&rows[index..index + ARRAY_HEADER], TILE_BYTES, TILE_BYTES * 2)?;
            ctx.read_buf(data, &mut pixels).await?;
            ctx.read_buf(data, &mut repeated).await?;
            ensure!(pixels == repeated && fog.set_tile([x, y], &pixels), "Fog tile changed");
        }
        ensure!(
            read::<{ ARRAY_HEADER * TILE_COUNT }>(ctx, table).await? == rows
                && read::<ARRAY_HEADER>(ctx, location).await? == header
                && ctx.read::<u64>(component + 32).await? == character
                && ctx.read::<u64>(slot).await? == component
                && ctx.read::<u64>(main).await? == character
                && ctx.read::<u64>(possessed).await? == character
                && strong_stamp(ctx, character).await? == owner
                && strong_stamp(ctx, component).await? == identity,
            "Fog player identity changed"
        );
        Ok(fog)
    }
}
