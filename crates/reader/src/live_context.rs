//! Validated read-only context and explicit evidence for guarded phase calculations.
use crate::error::ObservationConflict;
use crate::{Identity, ObjectStamp, RuntimeCache, path, platform, stamp};
use anyhow::{Context, Result, ensure};
use iced_x86::{Decoder, DecoderOptions, Mnemonic, Register};
use jmap_dumper::{
    mem::{Ctx, Ptr},
    objects::{FUObjectArray, UFunction, UObject, UStruct, ZBoolProperty},
};
use serde::{Deserialize, Serialize};
use starrupture_observation_model::observation::{
    Clocks, LiveContext, NativeStage, PauseState, PhaseEvidence, PlayerContext, ReadWindow,
    ViewMode, WaveObservation, WorldState,
};
use std::{
    collections::{BTreeMap, HashSet},
    path::Path as FilePath,
    time::{SystemTime, UNIX_EPOCH},
};
mod rail_layout;
mod runtime;
pub(crate) mod wave_layout;
use runtime::RuntimeBindings;
// Refresh cached sessions to include the local quartz depletion subsystem.
const BINDINGS_VERSION: u32 = 16;
const GATHERABLE_SUBSYSTEM: &str = "/Script/Chimera.CrGatherableSpawnersSubsystem";
const LOADING_MANAGER_CLASS: &str = "/Script/CommonLoadingScreen.LoadingScreenManager";
const LOADING_OWNER_FIELD: (&str, &str, usize) = ("Engine.World", "OwningGameInstance", 8);
const FIELDS: &[(&str, &str, usize)] = &[
    ("Engine.Level", "OwningWorld", 8),
    ("Engine.Level", "WorldSettings", 8),
    ("Engine.World", "PersistentLevel", 8),
    ("Engine.World", "GameState", 8),
    ("Engine.WorldSettings", "PauserPlayerState", 8),
    ("Engine.WorldSettings", "bEnableWorldOriginRebasing", 1),
    ("Engine.WorldSettings", "TimeDilation", 4),
    ("Chimera.CrPlayerControllerBase", "PlayerMainCharacter", 8),
    ("Chimera.CrPlayerControllerBase", "bReplInPauseMenu", 1),
    ("Chimera.CrCharacterPlayerBase", "bDead", 1),
    ("Chimera.CrCharacterPlayerBase", "BuildingDrone", 8),
    ("Chimera.CrCharacterPlayerBase", "FPPCamera", 8),
    ("Chimera.CrCharacterPlayerBase", "DroneCamera", 8),
    ("Engine.ActorComponent", "bIsActive", 1),
    ("Chimera.CrGameStateBase", "bIsGamePaused", 1),
];
const MINIMAP_FIELDS: &[(&str, &str, usize)] = &[
    ("Chimera.CrRadiationBordersSubsystem", "CurrentRadiationLevel", 4),
    ("Chimera.CrCharacterPlayerBase", "PlayerMapMenuDataComponent", 8),
    ("Chimera.CrPlayerMapMenuDataComponent", "EncodedFogOfWar", 16),
    ("Chimera.CrGameStateBase", "MapMenuDataReplicationHelper", 8),
    ("Chimera.CrMapMenuDataReplicationHelper", "CurrentRadiationLevelReplicated", 4),
    ("Chimera.CrMapMenuDataReplicationHelper", "BuildingsMarkerDataContainer", 288),
    ("Chimera.CrGameStateBase", "TeleportReplicator", 8),
    ("Chimera.CrTeleportReplicator", "TeleportersContainer", 288),
    ("Chimera.CrGameStateBase", "BaseCoreReplicationHelper", 8),
    ("Chimera.CrBaseCoreReplicationHelper", "BaseCoreDataContainer", 288),
    ("Chimera.CrZiplineActorsManagerWorldSubsystem", "SplinesData", 80),
    ("Engine.Character", "CharacterMovement", 8),
    ("Engine.CharacterMovementComponent", "CharacterOwner", 8),
    ("Engine.CharacterMovementComponent", "MovementMode", 1),
    ("Engine.CharacterMovementComponent", "CustomMovementMode", 1),
];
const WAVE_FIELDS: &[(&str, &str, usize)] = &[
    ("Chimera.CrGameStateBase", "WaveTimerActor", 8),
    ("Chimera.CrEnviroWaveTimerSubsystem", "TimerActor", 8),
    ("Chimera.CrEnviroWaveSubsystem", "CurrentPreWaveSubstage", 1),
    ("Chimera.CrEnviroWaveSubsystem", "CurrentFadeoutSubstage", 1),
    ("Chimera.CrEnviroWaveSubsystem", "CurrentGrowbackSubstage", 1),
    ("Chimera.CrWaveTimerActor", "NextTime", 4),
    ("Chimera.CrWaveTimerActor", "NextPhase", 4),
    ("Chimera.CrWaveTimerActor", "bPause", 1),
];
const GUEST_CLOCK_FIELDS: &[(&str, &str, usize)] = &[
    ("Engine.GameStateBase", "ReplicatedWorldTimeSecondsDouble", 8),
    ("Engine.GameStateBase", "ServerWorldTimeSecondsDelta", 4),
];
const GETTERS: &[&str] = &[
    "GetTimeSeconds",
    "GetAudioTimeSeconds",
    "GetRealTimeSeconds",
    "GetUnpausedTimeSeconds",
    "GetWorldOriginLocation",
];
#[derive(Serialize, Deserialize)]
pub(crate) struct Bindings {
    version: u32,
    identity: Identity,
    world: ObjectStamp,
    timer_subsystem: Option<ObjectStamp>,
    wave_subsystem: Option<ObjectStamp>,
    radiation_subsystem: Option<ObjectStamp>,
    zipline_subsystem: Option<ObjectStamp>,
    quartz_subsystem: Option<ObjectStamp>,
    loading_manager: Option<ObjectStamp>,
    core_positions: Option<CorePositions>,
    building_names: Option<ObjectStamp>,
    offsets: BTreeMap<String, u64>,
    masks: BTreeMap<String, u8>,
    getters: BTreeMap<String, u64>,
}
#[derive(Serialize, Deserialize)]
struct CorePositions {
    mass: ObjectStamp,
    persistent: ObjectStamp,
    transform: ObjectStamp,
}

fn property_key(class: &str, field: &str) -> String {
    format!("/Script/{class}:{field}")
}
impl Bindings {
    fn offset(&self, c: &str, f: &str) -> Result<u64> {
        self.offsets.get(&property_key(c, f)).copied().context("Missing live field")
    }
    fn validate(&self, id: &Identity) -> Result<()> {
        ensure!(
            self.version == BINDINGS_VERSION && self.identity == *id,
            "Stale live-context cache"
        );
        self.validate_fields(FIELDS)?;
        for g in GETTERS {
            ensure!(
                self.getters.get(*g).is_some_and(|o| (512..8192).contains(o)),
                "Invalid getter field"
            );
        }
        Ok(())
    }
    fn validate_fields(&self, fields: &[(&str, &str, usize)]) -> Result<()> {
        for &(class, field, _) in fields {
            ensure!((8..=262144).contains(&self.offset(class, field)?), "Invalid context offset");
            if field.starts_with('b') {
                ensure!(
                    self.masks.get(&property_key(class, field)).is_some_and(|mask| *mask != 0),
                    "Invalid bool mask"
                );
            }
        }
        Ok(())
    }
}
async fn world(ctx: &Ctx, cache: &RuntimeCache, b: &RuntimeBindings) -> Result<(u64, u64)> {
    let controller = Ptr::<UObject>::new(cache.controller.address, ctx.clone())?;
    let level =
        controller.outer_private().read().await?.context("Player level unavailable")?.address();
    stamp(ctx, level).await?;
    let world = ctx.read::<u64>(level + b.fields.owning_world).await?;
    let persistent = ctx.read::<u64>(world + b.fields.persistent_level).await?;
    ensure!(
        ctx.read::<u64>(persistent + b.fields.owning_world).await? == world,
        "World/level mismatch"
    );
    Ok((world, persistent))
}
async fn discover(process: &platform::Process, base: &RuntimeCache) -> Result<Bindings> {
    let ctx = jmap_dumper::connect_manual(
        crate::discovery_memory::DiscoveryMemory::new(process.clone()),
        base.config.clone(),
        None,
    )
    .await?;
    let array = Ptr::<FUObjectArray>::new(ctx.uobjectarray, ctx.clone())?;
    let count = array.num_elements().await?;
    let started = std::time::Instant::now();
    ensure!((1..=2_000_000).contains(&count), "Invalid registry size");
    let fields = || {
        FIELDS
            .iter()
            .chain(WAVE_FIELDS)
            .chain(GUEST_CLOCK_FIELDS)
            .chain(MINIMAP_FIELDS)
            .chain(std::iter::once(&LOADING_OWNER_FIELD))
            .chain(rail_layout::fields())
    };
    let wanted: HashSet<&str> = fields()
        .map(|(c, _, _)| c.rsplit('.').next().unwrap())
        .chain(GETTERS.iter().copied())
        .chain([
            "CrEnviroWaveTimerSubsystem",
            "IsGamePaused",
            "GetCurrentStageProgress",
            "GetTimeSinceLastWaveStarted",
        ])
        .collect();
    let mut offsets = BTreeMap::new();
    let mut masks = BTreeMap::new();
    let mut getters = BTreeMap::new();
    let (mut pause_fn, mut progress_fn, mut elapsed_fn) = (None, None, None);
    let mut subsystems = vec![];
    let mut core_objects = Vec::new();
    let mut loading_managers = Vec::new();
    let mut name_subsystems = Vec::new();
    let mut gatherable_subsystems = Vec::new();
    let loading_build = resident::supports_loading_screen(&process.identity.executable_sha256);
    for index in 0..count as usize {
        let Some(obj) = array.read_item_ptr(index).await? else {
            continue;
        };
        if obj.internal_index().read().await.ok() != Some(index as i32) {
            continue;
        }
        let name = obj.name_private().read().await?;
        if loading_build
            && name.starts_with("LoadingScreenManager_")
            && obj.object_flags().read().await?.bits() & (0x10 | 0x20 | 0x8000 | 0x10000) == 0
        {
            loading_managers.push(obj.address());
            continue;
        }
        if process.identity.executable_sha256 == crate::HOTFIX_041_HASH
            && name.starts_with("CrGatherableSpawnersSubsystem_")
            && obj.object_flags().read().await?.bits() & (0x10 | 0x20 | 0x8000 | 0x10000) == 0
        {
            gatherable_subsystems.push(obj.address());
            continue;
        }
        if name.starts_with("CrBuildingCustomNameSubsystem_")
            && obj.object_flags().read().await?.bits() & (0x10 | 0x20 | 0x8000 | 0x10000) == 0
        {
            name_subsystems.push(obj.address());
            continue;
        }
        if name == "TransformFragment"
            || name.starts_with("MassEntitySubsystem_")
            || name.starts_with("CrMassPersistentIDSubsystem_")
        {
            core_objects.push(obj.address());
            continue;
        }
        if !wanted.contains(name.as_str())
            && !name.starts_with("CrEnviroWaveTimerSubsystem_")
            && !name.starts_with("CrEnviroWaveSubsystem_")
            && !name.starts_with("CrRadiationBordersSubsystem_")
            && !name.starts_with("CrZiplineActorsManagerWorldSubsystem_")
        {
            continue;
        }
        let object_path = path(&ctx, obj.address()).await?;
        let optional_native = match object_path.as_str() {
            "/Script/Engine.GameplayStatics:IsGamePaused" => Some(&mut pause_fn),
            "/Script/Chimera.CrEnviroWaveSubsystem:GetCurrentStageProgress" => {
                Some(&mut progress_fn)
            }
            "/Script/Chimera.CrEnviroWaveSubsystem:GetTimeSinceLastWaveStarted" => {
                Some(&mut elapsed_fn)
            }
            _ => None,
        };
        if let Some(slot) = optional_native {
            *slot = Some(obj.cast::<UFunction>().func().read().await? as u64);
        }
        if GETTERS.contains(&name.as_str())
            && object_path == format!("/Script/Engine.GameplayStatics:{name}")
        {
            let function = obj.cast::<UFunction>().func().read().await? as u64;
            let mut bytes = [0u8; 192];
            ctx.read_buf(function, &mut bytes).await?;
            let mut decoder = Decoder::with_ip(64, &bytes, function, DecoderOptions::NONE);
            let mut found = vec![];
            while decoder.can_decode() {
                let i = decoder.decode();
                if i.memory_base() == Register::RAX
                    && ((name == "GetWorldOriginLocation" && i.mnemonic() == Mnemonic::Lea)
                        || (name != "GetWorldOriginLocation" && i.mnemonic() == Mnemonic::Movsd))
                {
                    found.push(i.memory_displacement64());
                }
                if i.mnemonic() == Mnemonic::Ret {
                    break;
                }
            }
            ensure!(
                found.len() == 1 && (512..8192).contains(&found[0]),
                "Unsupported native getter layout"
            );
            getters.insert(name.clone(), found[0]);
        }
        if fields().any(|(c, _, _)| object_path == format!("/Script/{c}")) {
            let mut props = obj.cast::<UStruct>().properties(false);
            let mut visits = 0;
            while let Some(prop) = props.next().await {
                visits += 1;
                ensure!(visits <= 4096, "Invalid property chain");
                let prop = prop?;
                let name = prop.zfield().name_private().read().await?;
                if let Some((c, f, size)) =
                    fields().find(|(c, f, _)| object_path == format!("/Script/{c}") && name == *f)
                {
                    let offset = prop.offset_internal().read().await?;
                    let owner_size = obj.cast::<UStruct>().properties_size().read().await?;
                    if prop.element_size().read().await? as usize != *size
                        || prop.array_dim().read().await? != 1
                        || offset < 0
                        || offset.checked_add(*size as i32).is_none_or(|end| end > owner_size)
                    {
                        ensure!(
                            !FIELDS.iter().any(|(class, field, _)| class == c && field == f),
                            "Unexpected live field layout"
                        );
                        continue;
                    }
                    if *c == "Engine.GameStateBase" {
                        use jmap::{EClassCastFlags, EPropertyFlags};
                        let cast = prop.zfield().cast_flags().await?;
                        let replicated =
                            prop.property_flags().read().await?.contains(EPropertyFlags::CPF_Net);
                        let valid = match *f {
                            "ReplicatedWorldTimeSecondsDouble" => {
                                replicated
                                    && cast.contains(EClassCastFlags::CASTCLASS_FDoubleProperty)
                            }
                            "ServerWorldTimeSecondsDelta" => {
                                cast.contains(EClassCastFlags::CASTCLASS_FFloatProperty)
                            }
                            _ => false,
                        };
                        if !valid {
                            continue;
                        }
                    }
                    if *f == "CurrentRadiationLevelReplicated"
                        && (!prop
                            .property_flags()
                            .read()
                            .await?
                            .contains(jmap::EPropertyFlags::CPF_Net)
                            || !prop
                                .zfield()
                                .cast_flags()
                                .await?
                                .contains(jmap::EClassCastFlags::CASTCLASS_FIntProperty))
                    {
                        continue;
                    }
                    let k = property_key(c, f);
                    offsets.insert(k.clone(), offset as u64);
                    if f.starts_with('b') {
                        masks.insert(k, prop.cast::<ZBoolProperty>().field_mask().read().await?);
                    }
                }
            }
        }
        if (name.starts_with("CrEnviroWaveTimerSubsystem_")
            || name.starts_with("CrEnviroWaveSubsystem_")
            || name.starts_with("CrRadiationBordersSubsystem_")
            || name.starts_with("CrZiplineActorsManagerWorldSubsystem_"))
            && obj.object_flags().read().await?.bits() & (0x10 | 0x20 | 0x8000 | 0x10000) == 0
        {
            subsystems.push(obj.address());
        }
    }
    if let Some(&time) = getters.get("GetTimeSeconds") {
        if let (Some(pause), Some(&pauser)) =
            (pause_fn, offsets.get(&property_key("Engine.WorldSettings", "PauserPlayerState")))
            && let Ok(offset) = wave_layout::pause_offset(&ctx, pause, time, pauser).await
        {
            getters.insert("PauseDelay".into(), offset);
        }
        if let (Some(progress), Some(elapsed)) = (progress_fn, elapsed_fn)
            && let Ok(fields) = wave_layout::phase_fields(&ctx, progress, elapsed, time).await
        {
            getters.insert("ActivePhase".into(), fields.implementation);
            getters.insert("WaveStart".into(), fields.start);
        }
    }
    let mut b = Bindings {
        version: BINDINGS_VERSION,
        identity: process.identity.clone(),
        world: base.controller.clone(),
        timer_subsystem: None,
        wave_subsystem: None,
        radiation_subsystem: None,
        zipline_subsystem: None,
        quartz_subsystem: None,
        loading_manager: None,
        core_positions: None,
        building_names: None,
        offsets,
        masks,
        getters,
    };
    b.validate(&process.identity)?;
    let (world, _) = world(&ctx, base, &RuntimeBindings::new(&b)?).await?;
    b.world = stamp(&ctx, world).await?;
    if let Ok(offset) = b.offset(LOADING_OWNER_FIELD.0, LOADING_OWNER_FIELD.1) {
        let game = ctx.read::<u64>(world + offset).await?;
        let mut owned = Vec::new();
        for address in loading_managers {
            if ctx.read::<u64>(address + 32).await? == game {
                let candidate = stamp(&ctx, address).await?;
                if path(&ctx, candidate.class).await? == LOADING_MANAGER_CLASS {
                    owned.push(candidate);
                }
            }
        }
        if owned.len() == 1 {
            b.loading_manager = owned.pop();
        }
    }
    let mut selected = vec![];
    let mut ziplines = vec![];
    for address in subsystems {
        if Ptr::<UObject>::new(address, ctx.clone())?
            .outer_private()
            .read()
            .await?
            .is_some_and(|o| o.address() == world)
        {
            let candidate = stamp(&ctx, address).await?;
            if candidate.name.starts_with("CrZiplineActorsManagerWorldSubsystem_") {
                if path(&ctx, candidate.class).await?
                    == "/Script/Chimera.CrZiplineActorsManagerWorldSubsystem"
                {
                    ziplines.push(candidate);
                }
                continue;
            }
            if !candidate.name.starts_with("CrRadiationBordersSubsystem_")
                || path(&ctx, candidate.class).await?
                    == "/Script/Chimera.CrRadiationBordersSubsystem"
            {
                selected.push(candidate);
            }
        }
    }
    let mut radiation = Vec::new();
    selected.retain(|stamp| {
        if stamp.name.starts_with("CrRadiationBordersSubsystem_") {
            radiation.push(stamp.clone());
            false
        } else {
            true
        }
    });
    if radiation.len() == 1 {
        b.radiation_subsystem = radiation.pop();
    }
    if ziplines.len() == 1 {
        b.zipline_subsystem = ziplines.pop();
    }
    b.core_positions = discover_core_positions(&ctx, core_objects, world).await.ok();
    let mut names = Vec::new();
    for address in name_subsystems {
        if ctx.read::<u64>(address + 32).await.ok() == Some(world)
            && let Ok(stamp) = stamp(&ctx, address).await
            && path(&ctx, stamp.class).await.as_deref().ok()
                == Some("/Script/Chimera.CrBuildingCustomNameSubsystem")
        {
            names.push(stamp);
        }
    }
    if names.len() == 1 {
        b.building_names = names.pop();
    }
    let mut gatherables = Vec::new();
    for address in gatherable_subsystems {
        let Ok(object) = Ptr::<UObject>::new(address, ctx.clone()) else {
            continue;
        };
        if object
            .outer_private()
            .read()
            .await
            .ok()
            .flatten()
            .is_some_and(|owner| owner.address() == world)
            && let Ok(candidate) = stamp(&ctx, address).await
            && path(&ctx, candidate.class).await.as_deref().ok() == Some(GATHERABLE_SUBSYSTEM)
        {
            gatherables.push(candidate);
        }
    }
    if gatherables.len() == 1 {
        b.quartz_subsystem = gatherables.pop();
    }
    let (timer, phase) = select_wave_subsystems(selected);
    b.timer_subsystem = timer;
    b.wave_subsystem = phase;
    eprintln!(
        "Live context setup inspected {count} registry slots in {} ms.",
        started.elapsed().as_millis()
    );
    Ok(b)
}
async fn discover_core_positions(
    ctx: &Ctx,
    candidates: Vec<u64>,
    world: u64,
) -> Result<CorePositions> {
    let mut mass = None;
    let mut persistent = None;
    let mut transform = None;
    for address in candidates {
        let outer: u64 = ctx.read(address + 32).await?;
        let object = stamp(ctx, address).await?;
        let slot = if object.name == "TransformFragment" {
            if path(ctx, address).await? != "/Script/MassCommon.TransformFragment" {
                continue;
            }
            &mut transform
        } else if outer == world {
            match path(ctx, object.class).await?.as_str() {
                "/Script/MassEntity.MassEntitySubsystem" => &mut mass,
                "/Script/ChimeraMassCommon.CrMassPersistentIDSubsystem" => &mut persistent,
                _ => continue,
            }
        } else {
            continue;
        };
        ensure!(slot.replace(object).is_none(), "Ambiguous Core position binding");
    }
    Ok(CorePositions {
        mass: mass.context("Mass entity subsystem unavailable")?,
        persistent: persistent.context("Persistent entity subsystem unavailable")?,
        transform: transform.context("Transform fragment unavailable")?,
    })
}

fn select_wave_subsystems(
    mut selected: Vec<ObjectStamp>,
) -> (Option<ObjectStamp>, Option<ObjectStamp>) {
    if selected.len() == 2 {
        if selected[0].name.starts_with("CrEnviroWaveSubsystem_") {
            selected.swap(0, 1);
        }
        if selected[0].name.starts_with("CrEnviroWaveTimerSubsystem_")
            && selected[1].name.starts_with("CrEnviroWaveSubsystem_")
        {
            let phase = selected.pop();
            return (selected.pop(), phase);
        }
    }
    (None, None)
}
fn finite(v: f64) -> Result<f64> {
    ensure!(v.is_finite() && v >= 0.0, "Invalid live clock/countdown");
    Ok(v)
}
fn signed_finite(v: f64) -> Result<f64> {
    ensure!(v.is_finite(), "Non-finite live value");
    Ok(v)
}
fn countdown(remaining: f64, waiting: bool, stopped: bool) -> Result<Option<f64>> {
    signed_finite(remaining)?;
    if waiting && !stopped {
        Ok(Some(finite(remaining)?))
    } else {
        Ok(None)
    }
}
async fn read_context(
    process: &platform::Process,
    base: &RuntimeCache,
    b: &RuntimeBindings,
    ctx: Ctx,
) -> Result<LiveContext> {
    b.validate(&process.identity)?;
    let wave = b.wave.as_ref().context("Validated wave subsystems unavailable")?;
    let (world, persistent) = world(&ctx, base, b).await?;
    ensure!(
        stamp(&ctx, world).await? == b.world
            && stamp(&ctx, wave.timer_subsystem.address).await? == wave.timer_subsystem
            && stamp(&ctx, wave.wave_subsystem.address).await? == wave.wave_subsystem,
        "Live world/subsystem identity changed"
    );
    let world_path = path(&ctx, world).await?;
    ensure!(
        world_path == "/Game/Chimera/Maps/ChimeraMain/ChimeraMain.ChimeraMain",
        "Unsupported world frame"
    );
    let settings = ctx.read::<u64>(persistent + b.fields.world_settings).await?;
    let state = ctx.read::<u64>(world + b.fields.game_state).await?;
    let settings_stamp = stamp(&ctx, settings).await?;
    let state_stamp = stamp(&ctx, state).await?;
    let controller = base.controller.address;
    let character = ctx.read::<u64>(controller + b.fields.main_character).await?;
    let character_stamp = stamp(&ctx, character).await?;
    ensure!(
        ctx.read::<u64>(controller + base.fields.character).await? == character,
        "Main character and possession disagree"
    );
    let timer = ctx.read::<u64>(state + wave.wave_timer_actor).await?;
    let timer_stamp = stamp(&ctx, timer).await?;
    ensure!(
        ctx.read::<u64>(wave.timer_subsystem.address + wave.timer_actor).await? == timer,
        "Independent timer references disagree"
    );
    let observed_start = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let time = finite(ctx.read::<f64>(world + b.clocks.simulation_seconds).await?)?;
    let audio = finite(ctx.read::<f64>(world + b.clocks.audio_seconds).await?)?;
    let real = finite(ctx.read::<f64>(world + b.clocks.real_seconds).await?)?;
    let unpaused = finite(ctx.read::<f64>(world + b.clocks.unpaused_seconds).await?)?;
    let origin_offset = b.clocks.world_origin;
    let origin = [
        ctx.read::<i32>(world + origin_offset).await?,
        ctx.read::<i32>(world + origin_offset + 4).await?,
        ctx.read::<i32>(world + origin_offset + 8).await?,
    ];
    let rebasing = b.fields.origin_rebasing.read(&ctx, settings).await?;
    let pauser = ctx.read::<u64>(settings + b.fields.pauser_player_state).await?;
    if pauser != 0 {
        stamp(&ctx, pauser).await?;
    }
    let pause_delay = signed_finite(ctx.read::<f64>(world + wave.pause_delay).await?)?;
    let menu = b.fields.menu_open.read(&ctx, controller).await?;
    let game_flag = b.fields.game_paused.read(&ctx, state).await?;
    let fpp = ctx.read::<u64>(character + b.fields.first_person_camera).await?;
    let drone_camera = ctx.read::<u64>(character + b.fields.drone_camera).await?;
    stamp(&ctx, fpp).await?;
    stamp(&ctx, drone_camera).await?;
    let fpp_active = b.fields.camera_active.read(&ctx, fpp).await?;
    let drone_active = b.fields.camera_active.read(&ctx, drone_camera).await?;
    let drone = ctx.read::<u64>(character + b.fields.building_drone).await?;
    if drone != 0 {
        stamp(&ctx, drone).await?;
    }
    let dead = b.fields.player_dead.read(&ctx, character).await?;
    let view = if !dead && drone != 0 && drone_active && !fpp_active {
        ViewMode::BuilderDrone
    } else if !dead && drone == 0 && fpp_active && !drone_active {
        ViewMode::OnFoot
    } else {
        ViewMode::Unknown
    };
    let sub = wave.timer_subsystem.address;
    let timer_layout = b.timer.as_ref().context("Missing verified timer layout")?;
    timer_layout.verify(&ctx).await?;
    let fields = timer_layout.fields;
    let timing_configuration = match &b.timer_config {
        Some(layout) => layout.read(&ctx, sub).await.ok(),
        None => None,
    };
    // Private offsets are corroborated by the current native save/load methods.
    let remaining = signed_finite(ctx.read::<f32>(sub + fields.remaining).await? as f64)?;
    ensure!(remaining <= 86400., "Waiting countdown out of supported range");
    let waiting = ctx.read::<u8>(sub + fields.waiting).await? != 0;
    let wave_pause = ctx.read::<u8>(sub + fields.paused).await? != 0;
    let previous = ctx.read::<u8>(sub + fields.previous).await?;
    let stopped = ctx.read::<u8>(sub + fields.stopped).await? != 0;
    let waves = ctx.read::<i64>(sub + fields.waves).await?;
    ensure!((0..=10000000).contains(&waves), "Invalid wave counter");
    let actor_next_time = ctx.read::<f32>(timer + wave.actor_next_time).await?;
    let actor_next_phase = ctx.read::<i32>(timer + wave.actor_next_phase).await?;
    let actor_pause = wave.actor_paused.read(&ctx, timer).await?;
    let phase_pointer =
        ctx.read::<u64>(wave.wave_subsystem.address + wave.phase_fields.implementation).await?;
    let phase_evidence = match crate::live_phase::read_with_clock(
        &ctx,
        wave.wave_subsystem.address,
        base.config.image_base,
        settings,
        &b.phase_clock,
        Some(timer_layout.save_method),
        wave.phase_fields,
    )
    .await
    {
        Ok((pointer, value)) => {
            ensure!(pointer == phase_pointer, ObservationConflict::Phase);
            value
        }
        Err(_) => PhaseEvidence::Unavailable,
    };
    let mut substages = [0u8; 3];
    for (index, offset) in [wave.pre_wave_substage, wave.fadeout_substage, wave.growback_substage]
        .into_iter()
        .enumerate()
    {
        substages[index] = ctx.read::<u8>(wave.wave_subsystem.address + offset).await?;
    }
    smol::Timer::after(std::time::Duration::from_millis(30)).await;
    let end_time = finite(ctx.read::<f64>(world + b.clocks.simulation_seconds).await?)?;
    ensure!(
        end_time >= time && end_time - time < 2.,
        "Simulation clock jumped during live observation"
    );
    ensure!(
        ctx.read::<u64>(state + wave.wave_timer_actor).await? == timer
            && stamp(&ctx, world).await? == b.world
            && stamp(&ctx, settings).await? == settings_stamp
            && stamp(&ctx, state).await? == state_stamp
            && stamp(&ctx, timer).await? == timer_stamp
            && stamp(&ctx, character).await? == character_stamp,
        "Live identities changed during observation"
    );
    ensure!(
        ctx.read::<u64>(controller + b.fields.main_character).await? == character,
        "Player changed during observation"
    );
    process.ensure_alive()?;
    if let (Some(layout), Some(configuration)) = (&b.timer_config, timing_configuration) {
        ensure!(
            layout.unchanged(&ctx, sub, configuration).await?,
            ObservationConflict::TimerConfiguration
        );
    }
    ensure!(
        stamp(&ctx, wave.wave_subsystem.address).await? == wave.wave_subsystem
            && ctx
                .read::<u64>(wave.wave_subsystem.address + wave.phase_fields.implementation)
                .await?
                == phase_pointer
            && (ctx.read::<u8>(sub + fields.waiting).await? != 0) == waiting
            && ctx.read::<u8>(sub + fields.previous).await? == previous,
        ObservationConflict::Wave
    );
    let paused = if pauser != 0 && pause_delay <= time {
        Some(true)
    } else if end_time > time {
        Some(false)
    } else {
        None
    };
    let countdown = countdown(remaining, waiting, stopped)?;
    let main_character_path = path(&ctx, character).await?;
    let controller_path = path(&ctx, controller).await?;
    let persistent_level_path = path(&ctx, persistent).await?;
    let time_dilation = f64::from(ctx.read::<f32>(settings + b.fields.time_dilation).await?);
    Ok(LiveContext {
        player: PlayerContext {
            dead,
            view_mode: view,
            main_character_name: character_stamp.name,
            main_character_path,
            controller_path,
            first_person_active: fpp_active,
            drone_active,
            drone_present: drone != 0,
        },
        world: WorldState {
            world_path,
            persistent_level_path,
            origin,
            origin_rebasing_enabled: rebasing,
            map_coordinates_compatible: origin == [0, 0, 0] && !rebasing,
        },
        clocks: Clocks {
            simulation_seconds: end_time,
            audio_seconds: audio,
            real_seconds: real,
            unpaused_seconds: unpaused,
            simulation_at_start: time,
            time_dilation,
        },
        pause: PauseState {
            paused,
            menu_open: menu,
            pauser_present: pauser != 0,
            pause_delay_seconds: pause_delay,
            game_state_pause_flag: game_flag,
        },
        wave: WaveObservation {
            waiting,
            disabled: stopped,
            specific_pause: wave_pause,
            wave_count: waves,
            previous_stage: NativeStage::try_from(previous).ok(),
            waiting_remaining_seconds: countdown,
            native_waiting_countdown: countdown.is_some(),
            actor_next_time: actor_next_time.is_finite().then_some(f64::from(actor_next_time)),
            actor_next_phase,
            actor_paused: actor_pause,
            phase: phase_evidence,
            configuration: timing_configuration,
            substages,
            replicated: None,
        },
        window: ReadWindow {
            started_ms: observed_start as u64,
            completed_ms: SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64,
            atomic: false,
        },
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_validated_waiting_has_eta() {
        assert_eq!(countdown(123.0, true, false).unwrap(), Some(123.0));
        assert_eq!(countdown(119.0, false, false).unwrap(), None);
        assert_eq!(countdown(-1.0, false, false).unwrap(), None);
        assert_eq!(countdown(123.0, true, true).unwrap(), None);
        assert!(countdown(-1.0, true, false).is_err());
        assert!(countdown(f64::NAN, false, false).is_err());
    }
}
fn write_bindings(path: &FilePath, b: &Bindings) -> Result<()> {
    let temporary = path.with_file_name(format!("live-{}.tmp", std::process::id()));
    std::fs::write(&temporary, serde_json::to_vec_pretty(b)?)?;
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    std::fs::rename(temporary, path)?;
    Ok(())
}

pub(crate) mod resident;

pub(crate) mod probe;
