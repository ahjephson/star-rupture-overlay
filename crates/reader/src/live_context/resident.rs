//! Persistent read-only context with live allocation and ownership guards.
use super::{
    Bindings, LOADING_MANAGER_CLASS, LOADING_OWNER_FIELD, RuntimeBindings, discover, finite,
    read_context, world, write_bindings,
};
use crate::{ObjectStamp, RuntimeCache, platform, stamp};
use anyhow::{Context, Result, ensure};
use jmap_dumper::{
    mem::{Ctx, Ptr},
    objects::UObject,
};
use starrupture_observation_model::observation::LiveContext;
use std::path::Path as FilePath;
#[path = "fog.rs"]
mod fog;
mod guest_wave;
#[path = "landmarks.rs"]
mod landmarks;
mod quartz;
#[path = "raid.rs"]
mod raid;
#[path = "zipline_path.rs"]
mod zipline_path;
pub(super) use landmarks::supports_loading_screen;
pub(crate) use raid::{Bindings as RaidBindings, Unlock as RaidUnlock};
#[path = "rail.rs"]
pub(crate) mod rail;
#[cfg(test)]
#[path = "rail_probe.rs"]
mod rail_probe;

#[derive(PartialEq)]
struct StrongStamp {
    basic: ObjectStamp,
    serial: i32,
    name_bits: u64,
}
async fn strong_stamp(ctx: &Ctx, address: u64) -> Result<StrongStamp> {
    use jmap_dumper::objects::FChunkedFixedUObjectArray;
    let basic = stamp(ctx, address).await?;
    ensure!(ctx.struct_member("FUObjectItem", "SerialNumber") == 16, "Registry serial layout");
    let array = Ptr::<FChunkedFixedUObjectArray>::new(
        ctx.uobjectarray + ctx.struct_member("FUObjectArray", "ObjObjects") as u64,
        ctx.clone(),
    )?;
    let item = array.read_item_ptr(basic.index as usize).await?;
    Ok(StrongStamp {
        basic,
        serial: ctx.read::<i32>(item.address() + 16).await?,
        name_bits: ctx.read::<u64>(address + 24).await?,
    })
}
type FirstPersonSince = ([StrongStamp; 2], f32);
const GAMEPLAY_SETTLE_SECONDS: f64 = 1.0;

#[derive(Default)]
struct GameplayReadiness {
    since: Option<([StrongStamp; 2], f64)>,
    ready: bool,
}

impl GameplayReadiness {
    fn observe(
        &mut self,
        camera: Option<[StrongStamp; 2]>,
        simulation: f64,
        loading: bool,
    ) -> bool {
        if loading {
            self.since = None;
            return false;
        }
        if self.ready {
            return true;
        }
        let Some(camera) = camera else {
            self.since = None;
            return false;
        };
        let since = self
            .since
            .as_ref()
            .filter(|(previous, since)| *previous == camera && *since <= simulation)
            .map_or(simulation, |(_, since)| *since);
        self.since = Some((camera, since));
        self.ready = simulation - since >= GAMEPLAY_SETTLE_SECONDS;
        self.ready
    }
}

struct LoadingScreen {
    manager: StrongStamp,
    game_instance: u64,
    owner_offset: u64,
}

impl LoadingScreen {
    // On public Update 3 this byte follows the lifetime of the active loading-screen widget.
    // The manager is 200 bytes and has this same transition during an in-world teleport.
    const VISIBLE: u64 = 177;

    async fn bind(ctx: &Ctx, record: &Bindings, world: u64) -> Result<Option<Self>> {
        let Some(target) = record.loading_manager.as_ref() else {
            return Ok(None);
        };
        let manager = strong_stamp(ctx, target.address).await?;
        let owner_offset = record.offset(LOADING_OWNER_FIELD.0, LOADING_OWNER_FIELD.1)?;
        let game_instance: u64 = ctx.read(world + owner_offset).await?;
        ensure!(
            supports_loading_screen(&record.identity.executable_sha256)
                && manager.basic == *target
                && crate::path(ctx, target.class).await? == LOADING_MANAGER_CLASS
                && Ptr::<jmap_dumper::objects::UStruct>::new(target.class, ctx.clone())?
                    .properties_size()
                    .read()
                    .await?
                    == 200
                && game_instance != 0
                && ctx.read::<u64>(target.address + 32).await? == game_instance,
            "Loading-screen manager binding changed"
        );
        Ok(Some(Self {
            manager,
            game_instance,
            owner_offset,
        }))
    }

    async fn visible(&self, ctx: &Ctx, world: u64) -> Result<bool> {
        let address = self.manager.basic.address;
        let flag: u8 = ctx.read(address + Self::VISIBLE).await?;
        ensure!(
            flag <= 1
                && strong_stamp(ctx, address).await? == self.manager
                && ctx.read::<u64>(address + 32).await? == self.game_instance
                && ctx.read::<u64>(world + self.owner_offset).await? == self.game_instance
                && ctx.read::<u8>(address + Self::VISIBLE).await? == flag,
            "Loading-screen state changed during the read"
        );
        Ok(flag == 1)
    }
}

fn first_person_frame(
    previous: Option<FirstPersonSince>,
    verified: Option<[StrongStamp; 2]>,
    timestamp: f32,
) -> (Option<FirstPersonSince>, bool) {
    let Some(camera) = verified else {
        return (None, false);
    };
    let since = previous
        .filter(|(prior_camera, since)| *prior_camera == camera && *since <= timestamp)
        .map_or(timestamp, |(_, since)| since);
    (Some((camera, since)), timestamp > since)
}

#[derive(Clone)]
pub(crate) struct LandmarkSnapshot {
    positions: landmarks::Cache,
    pub(crate) quartz_catching_up: bool,
    zipline_segments: std::sync::Arc<[starrupture_observation_model::compass::ZiplineSegment]>,
    zipline_actors: Vec<u64>,
    quartz_caves: std::sync::Arc<[starrupture_observation_model::compass::QuartzCave]>,
    unlocked: [bool; 4],
    unlocks_known: bool,
}

pub(crate) struct Resident {
    bindings: RuntimeBindings,
    record: std::sync::Arc<Bindings>,
    ctx: Ctx,
    anchors: Vec<StrongStamp>,
    wave_anchors: Option<[StrongStamp; 2]>,
    role: crate::overlay_stream::SessionRole,
    guest_wave: Option<guest_wave::Timer>,
    level: u64,
    persistent: u64,
    settings: u64,
    player: u64,
    state: u64,
    last_sim: f64,
    first_person_since: Option<FirstPersonSince>,
    gameplay: GameplayReadiness,
    loading_screen: Option<LoadingScreen>,
    landmarks: landmarks::Cache,
    quartz: quartz::Reader,
    locked_zipline: Option<[f64; 2]>,
    zipline_path: zipline_path::Cache,
    habitat_candidates: Option<landmarks::HabitatCandidates>,
    landmark_unlocks: Option<crate::codex::LandmarkUnlocks>,
    landmark_unlocked: ([bool; 4], Option<std::time::Instant>),
}
impl Resident {
    pub(crate) fn record(&self) -> std::sync::Arc<Bindings> {
        self.record.clone()
    }
    pub(crate) fn proof(&self) -> Vec<(ObjectStamp, i32, u64)> {
        self.anchors.iter().map(|s| (s.basic.clone(), s.serial, s.name_bits)).collect()
    }
    pub(crate) fn matches_proof(&self, proof: &[(ObjectStamp, i32, u64)]) -> bool {
        self.anchors.len() == proof.len()
            && self
                .anchors
                .iter()
                .zip(proof)
                .all(|(a, b)| a.basic == b.0 && a.serial == b.1 && a.name_bits == b.2)
    }
    pub(crate) fn world_address(&self) -> u64 {
        self.bindings.world.address
    }
    pub(crate) fn context(&self) -> Ctx {
        self.ctx.clone()
    }
    pub(crate) async fn open(
        process: &platform::Process,
        base: &RuntimeCache,
        directory: &FilePath,
    ) -> Result<Self> {
        let file = directory.join("live-context.json");
        if let Ok(record) = crate::cache::read_json::<Bindings>(&file, 65536)
            && let Ok(resident) =
                Self::from_record(process, base, std::sync::Arc::new(record)).await
        {
            eprintln!("Live context reused validated session bindings.");
            return Ok(resident);
        }
        let record = std::sync::Arc::new(discover(process, base).await?);
        let resident = Self::from_record(process, base, record.clone()).await?;
        write_bindings(&file, &record)?;
        Ok(resident)
    }
    pub(crate) async fn from_record(
        process: &platform::Process,
        base: &RuntimeCache,
        record: std::sync::Arc<Bindings>,
    ) -> Result<Self> {
        let b = RuntimeBindings::new(&record)?;
        b.validate(&process.identity)?;
        let ctx = jmap_dumper::connect_manual(process.clone(), base.config.clone(), None).await?;
        let (world, persistent) = world(&ctx, base, &b).await?;
        ensure!(stamp(&ctx, world).await? == b.world, "Resident world changed");
        ensure!(
            crate::path(&ctx, world).await?
                == "/Game/Chimera/Maps/ChimeraMain/ChimeraMain.ChimeraMain",
            "Unsupported world frame"
        );
        let level = Ptr::<UObject>::new(base.controller.address, ctx.clone())?
            .outer_private()
            .read()
            .await?
            .context("Controller level")?
            .address();
        let settings = ctx.read::<u64>(persistent + b.fields.world_settings).await?;
        let state = ctx.read::<u64>(world + b.fields.game_state).await?;
        let player: u64 = ctx.read(base.controller.address + base.fields.player).await?;
        let mut anchors = Vec::new();
        for address in [base.controller.address, world, level, persistent, settings, player, state]
        {
            anchors.push(strong_stamp(&ctx, address).await?);
        }
        let last_sim = finite(ctx.read::<f64>(world + b.clocks.simulation_seconds).await?)?;
        let loading_screen = LoadingScreen::bind(&ctx, &record, world).await?;
        let role = crate::recipe_pins::session_role(&ctx, world).await.unwrap_or_default();
        let guest_wave = (role == crate::overlay_stream::SessionRole::Guest)
            .then(|| guest_wave::Timer::new(&record).ok())
            .flatten();
        let mut resident = Self {
            bindings: b,
            record,
            ctx,
            anchors,
            wave_anchors: None,
            role,
            guest_wave,
            level,
            persistent,
            settings,
            player,
            state,
            last_sim,
            first_person_since: None,
            gameplay: GameplayReadiness::default(),
            loading_screen,
            landmarks: landmarks::Cache::default(),
            quartz: quartz::Reader::default(),
            locked_zipline: None,
            zipline_path: Default::default(),
            habitat_candidates: None,
            landmark_unlocks: None,
            landmark_unlocked: Default::default(),
        };
        resident.menu(process, base).await?;
        Ok(resident)
    }
    async fn guard(&self, process: &platform::Process, base: &RuntimeCache) -> Result<()> {
        process.ensure_alive()?;
        for anchor in &self.anchors {
            ensure!(
                strong_stamp(&self.ctx, anchor.basic.address).await? == *anchor,
                "Resident object/serial changed"
            );
        }
        let b = &self.bindings;
        let ctx = &self.ctx;
        let (world, persistent) = world(ctx, base, b).await?;
        ensure!(
            world == b.world.address
                && persistent == self.persistent
                && ctx.read::<u64>(base.controller.address + 32).await? == self.level
                && ctx.read::<u64>(persistent + b.fields.world_settings).await? == self.settings
                && ctx.read::<u64>(world + b.fields.game_state).await? == self.state
                && ctx.read::<u64>(base.controller.address + base.fields.player).await?
                    == self.player
                && ctx.read::<u64>(self.player + base.fields.player_controller).await?
                    == base.controller.address,
            "Resident world/player ownership changed"
        );
        Ok(())
    }
    pub(crate) async fn menu(
        &mut self,
        process: &platform::Process,
        base: &RuntimeCache,
    ) -> Result<Option<bool>> {
        self.guard(process, base).await?;
        let b = &self.bindings;
        let before = b.fields.menu_open.read(&self.ctx, base.controller.address).await?;
        let sim =
            finite(self.ctx.read::<f64>(b.world.address + b.clocks.simulation_seconds).await?)?;
        ensure!(sim >= self.last_sim, "Resident simulation clock regressed");
        self.guard(process, base).await?;
        if b.fields.menu_open.read(&self.ctx, base.controller.address).await? != before {
            return Ok(None);
        }
        self.last_sim = sim;
        Ok(Some(before))
    }
    pub(crate) async fn gameplay_ready(
        &mut self,
        process: &platform::Process,
        base: &RuntimeCache,
        menu: bool,
    ) -> bool {
        let loading = match &self.loading_screen {
            Some(screen) => screen.visible(&self.ctx, self.world_address()).await.unwrap_or(true),
            None => false,
        };
        if loading || self.gameplay.ready {
            return self.gameplay.observe(None, self.last_sim, loading);
        }
        let camera = if !menu {
            async {
                let camera = self.first_person_camera(base).await?;
                self.guard(process, base).await?;
                ensure!(
                    !self
                        .bindings
                        .fields
                        .menu_open
                        .read(&self.ctx, base.controller.address)
                        .await?
                        && self.first_person_camera(base).await? == camera,
                    "Gameplay camera changed"
                );
                Ok::<_, anyhow::Error>(camera)
            }
            .await
            .ok()
        } else {
            None
        };
        self.gameplay.observe(camera, self.last_sim, false)
    }

    pub(crate) fn reset_navigation_frame(&mut self) {
        self.first_person_since = None;
    }

    pub(crate) async fn compass(
        &mut self,
        process: &platform::Process,
        base: &RuntimeCache,
        binding: &mut crate::compass::Binding,
        minimap: bool,
        landmarks: Option<&LandmarkSnapshot>,
    ) -> Result<starrupture_observation_model::compass::Sample> {
        let started = crate::overlay_stream::clock_ms();
        let previous_camera = self.first_person_since.take();
        let menu = self.menu(process, base).await?.context("Navigation menu changed")?;
        let sim = self
            .ctx
            .read::<f64>(self.bindings.world.address + self.bindings.clocks.simulation_seconds)
            .await?;
        let origin = crate::compass::origin(
            &self.ctx,
            self.bindings.world.address + self.bindings.clocks.world_origin,
        )
        .await?;
        let first_person = if minimap && !menu {
            self.first_person_camera(base).await.ok()
        } else {
            None
        };
        let (mut sample, camera_timestamp) = binding
            .sample(
                &self.ctx,
                base,
                crate::compass::View {
                    world: self.bindings.world.address,
                    state: self.state,
                    simulation: sim,
                    origin,
                    menu,
                    started,
                },
            )
            .await?;
        self.guard(process, base).await?;
        ensure!(
            crate::compass::origin(
                &self.ctx,
                self.bindings.world.address + self.bindings.clocks.world_origin
            )
            .await?
                == origin,
            "Navigation world origin changed"
        );
        if minimap && !menu && sample.map_unlocked == Some(true) {
            // Reuse the validated main-character path. An unavailable position leaves the compass usable.
            if let Ok((player, heading)) = crate::sample_context_with_rotation(
                process,
                base,
                self.ctx.clone(),
                binding.character_yaw,
            )
            .await
            {
                let first_person = if let Some(before) = first_person {
                    self.first_person_camera(base).await.ok().filter(|after| *after == before)
                } else {
                    None
                };
                let verified_first_person = first_person.is_some();
                let (camera_since, fresh_first_person) =
                    first_person_frame(previous_camera, first_person, camera_timestamp);
                // The capsule can wait for movement before turning. Use the responsive camera
                // only after observing a new frame in the verified first-person view.
                self.first_person_since = camera_since;
                sample.map_position = Some([player.position.x, player.position.y]);
                sample.map_heading = if verified_first_person {
                    fresh_first_person.then_some(sample.heading)
                } else {
                    heading
                };
                sample.terrain_layer = self.terrain_layer().await.ok();
            }
            if let Some(position) = sample.map_position {
                (sample.riding_zipline, sample.zipline_route) = self
                    .zipline_path
                    .sample(
                        &self.ctx,
                        base,
                        &self.record,
                        position,
                        landmarks.map(|snapshot| &snapshot.positions.tracks),
                    )
                    .await;

                if let Some(landmarks) = landmarks {
                    sample.landmarks = landmarks.positions.nearest(
                        position,
                        sample.riding_zipline,
                        &mut self.locked_zipline,
                    );
                    sample.landmark_unlocked = landmarks.unlocked;
                    sample.landmarks_known = landmarks.unlocks_known;
                    sample.quartz_caves = landmarks.quartz_caves.clone();
                    sample.zipline_segments = landmarks.zipline_segments.clone();
                    if sample.zipline_route.is_some() {
                        let components = &landmarks.positions.zipline_components;
                        let route_lines: std::collections::HashSet<_> = self
                            .zipline_path
                            .route_actors()
                            .iter()
                            .filter_map(|actor| components.get(actor))
                            .collect();
                        for (index, actor) in landmarks.zipline_actors.iter().enumerate() {
                            if components.get(actor).is_some_and(|line| route_lines.contains(line))
                            {
                                sample.zipline_highlight.insert(index);
                            }
                        }
                    }
                } else {
                    self.locked_zipline = None;
                }
            }
            sample.finished_ms = crate::overlay_stream::clock_ms();
        }
        Ok(sample)
    }
    pub(crate) async fn landmark_snapshot(
        &mut self,
        process: &platform::Process,
        base: &RuntimeCache,
        budget: &platform::ReadBudget,
        position: [f64; 2],
        quartz_targets: Option<&[[f64; 2]]>,
    ) -> Result<LandmarkSnapshot> {
        self.guard(process, base).await?;
        self.refresh_landmarks().await;
        self.guard(process, base).await?;
        budget.renew(120);
        let world = self.bindings.world.address;
        let origin_at = world + self.bindings.clocks.world_origin;
        let (quartz_caves, quartz_catching_up) = if let Some(quartz_targets) = quartz_targets
            && crate::compass::origin(&self.ctx, origin_at)
                .await
                .is_ok_and(|origin| origin == [0; 3])
        {
            let local_depletion = (self.role == crate::overlay_stream::SessionRole::SinglePlayer
                && self.bindings.identity.executable_sha256 == crate::HOTFIX_041_HASH)
                .then_some(self.record.quartz_subsystem.as_ref())
                .flatten();
            let quartz = self
                .quartz
                .sample(
                    &self.ctx,
                    [world, self.persistent, self.settings],
                    self.bindings.fields.owning_world,
                    quartz_targets,
                    local_depletion,
                )
                .await;
            if crate::compass::origin(&self.ctx, origin_at)
                .await
                .is_ok_and(|origin| origin == [0; 3])
            {
                quartz.map_or_else(|_| Default::default(), |caves| (caves, self.quartz.catching_up))
            } else {
                self.quartz = quartz::Reader::default();
                Default::default()
            }
        } else {
            self.quartz = quartz::Reader::default();
            Default::default()
        };
        budget.renew(50);
        self.guard(process, base).await?;
        let (zipline_segments, zipline_actors) =
            landmarks::nearby_zipline_segments(&self.landmarks.tracks, position);
        Ok(LandmarkSnapshot {
            positions: self.landmarks.clone(),
            zipline_segments,
            zipline_actors,
            quartz_catching_up,
            quartz_caves,
            unlocked: self.landmark_unlocked.0,
            unlocks_known: self.landmark_unlocked.1.is_some(),
        })
    }
    async fn first_person_camera(&self, base: &RuntimeCache) -> Result<[StrongStamp; 2]> {
        let ctx = &self.ctx;
        let fields = &self.bindings.fields;
        let controller = base.controller.address;
        let character: u64 = ctx.read(controller + fields.main_character).await?;
        ensure!(
            character != 0
                && ctx.read::<u64>(controller + base.fields.character).await? == character
                && ctx.read::<u64>(character + fields.building_drone).await? == 0
                && !fields.player_dead.read(ctx, character).await?,
            "First-person character view unavailable"
        );
        let camera: u64 = ctx.read(character + fields.first_person_camera).await?;
        let drone_camera: u64 = ctx.read(character + fields.drone_camera).await?;
        ensure!(
            camera != 0
                && drone_camera != 0
                && camera != drone_camera
                && fields.camera_active.read(ctx, camera).await?
                && !fields.camera_active.read(ctx, drone_camera).await?,
            "First-person camera is not the active view"
        );
        Ok([strong_stamp(ctx, character).await?, strong_stamp(ctx, camera).await?])
    }
    async fn terrain_layer(&self) -> Result<starrupture_observation_model::compass::TerrainLayer> {
        use starrupture_observation_model::compass::TerrainLayer;
        let level = if self.role == crate::overlay_stream::SessionRole::Guest {
            self.replicated_terrain_level().await?
        } else {
            self.local_terrain_level().await?
        };
        match level {
            0 => Ok(TerrainLayer::Initial),
            1 => Ok(TerrainLayer::Expanded),
            _ => anyhow::bail!("Unsupported radiation level"),
        }
    }

    async fn replicated_terrain_level(&self) -> Result<i32> {
        let offset = self
            .record
            .offset("Chimera.CrMapMenuDataReplicationHelper", "CurrentRadiationLevelReplicated")?;
        let (slot, allocation) = self.map_replication_helper().await?;
        let map = allocation.basic.address;
        let level: i32 = self.ctx.read(map + offset).await?;
        ensure!(
            self.ctx.read::<i32>(map + offset).await? == level
                && self.ctx.read::<u64>(slot).await? == map
                && strong_stamp(&self.ctx, map).await? == allocation,
            "Replicated terrain layer changed during sampling"
        );
        Ok(level)
    }

    async fn local_terrain_level(&self) -> Result<i32> {
        let offset =
            self.record.offset("Chimera.CrRadiationBordersSubsystem", "CurrentRadiationLevel")?;
        let target =
            self.record.radiation_subsystem.as_ref().context("Radiation subsystem unavailable")?;
        let address = target.address;
        let allocation = strong_stamp(&self.ctx, address).await?;
        ensure!(
            allocation.basic == *target
                && self.ctx.read::<u64>(address + 32).await? == self.world_address(),
            "Radiation subsystem ownership changed"
        );
        let level: i32 = self.ctx.read(address + offset).await?;
        ensure!(
            strong_stamp(&self.ctx, address).await? == allocation
                && self.ctx.read::<u64>(address + 32).await? == self.world_address()
                && self.ctx.read::<i32>(address + offset).await? == level,
            "Radiation subsystem changed during sampling"
        );
        Ok(level)
    }
    pub(crate) fn session_role(&self) -> crate::overlay_stream::SessionRole {
        self.role
    }

    pub(crate) fn has_wave_bindings(&self) -> bool {
        if self.role == crate::overlay_stream::SessionRole::Guest {
            self.guest_wave.is_some()
        } else {
            self.bindings.wave.is_some()
        }
    }

    async fn guard_wave(&self, anchors: &[StrongStamp; 2]) -> Result<()> {
        for anchor in anchors {
            let address = anchor.basic.address;
            ensure!(
                strong_stamp(&self.ctx, address).await? == *anchor
                    && self.ctx.read::<u64>(address + 32).await? == self.world_address(),
                "Wave subsystem allocation or ownership changed"
            );
        }
        Ok(())
    }

    pub(crate) async fn snapshot(
        &mut self,
        process: &platform::Process,
        base: &RuntimeCache,
    ) -> Result<LiveContext> {
        if self.role == crate::overlay_stream::SessionRole::Guest {
            return self.guest_snapshot(process, base).await;
        }
        self.menu(process, base).await?;
        if self.wave_anchors.is_none() {
            let wave =
                self.bindings.wave.as_ref().context("Validated wave subsystems unavailable")?;
            let timer = strong_stamp(&self.ctx, wave.timer_subsystem.address).await?;
            let phase = strong_stamp(&self.ctx, wave.wave_subsystem.address).await?;
            ensure!(
                timer.basic == wave.timer_subsystem && phase.basic == wave.wave_subsystem,
                "Wave subsystem identity changed"
            );
            let anchors = [timer, phase];
            self.guard_wave(&anchors).await?;
            self.bindings.bind_timer(&self.ctx, base.config.image_base).await?;
            self.wave_anchors = Some(anchors);
        }
        let anchors = self.wave_anchors.as_ref().context("Wave allocation guards unavailable")?;
        self.guard_wave(anchors).await?;
        let value = read_context(process, base, &self.bindings, self.ctx.clone()).await?;
        self.guard_wave(anchors).await?;
        self.menu(process, base).await?;
        Ok(value)
    }
}

#[cfg(test)]
mod landmark_probe {
    use super::*;
    #[test]
    #[ignore = "read-only live landmark calibration"]
    fn live_landmark_probe() -> Result<()> {
        use std::{path::PathBuf, sync::Arc};
        let directory = PathBuf::from(std::env::var_os("LANDMARK_PROBE_DIR").context("probe dir")?);
        std::fs::create_dir_all(&directory)?;
        let budget = platform::ReadBudget::new(Arc::new(Default::default()));
        budget.renew(90000);
        let process = platform::find_game(budget.clone())?;
        smol::block_on(async {
            let base = crate::overlay_stream::load_base(&process, &directory).await?;
            let resident = Resident::open(&process, &base, &directory).await?;
            let started = std::time::Instant::now();
            budget.renew(100);
            let [habitats, cores, map_teleporters] = resident.map_buildings().await?;
            let teleporters =
                resident.teleporter_positions().await.context("Live teleporter lookup")?;
            println!(
                "{} live Teleporter positions and {} map Teleporter markers",
                teleporters.len(),
                map_teleporters.len()
            );
            let endpoints = resident.zipline_endpoints().await?;
            let positions =
                resident.live_core_positions().await.context("Live Base Core lookup")?;
            let live_habitats =
                resident.live_habitat_positions(&mut None).await.context("Live Habitat lookup")?;
            ensure!(!live_habitats.is_empty(), "No live Habitats");
            println!(
                "{} live Habitat positions and {} map Habitat markers",
                live_habitats.len(),
                habitats.len()
            );
            if !habitats.is_empty() {
                ensure!(habitats.len() == live_habitats.len(), "Habitat marker count differs");
                for point in &habitats {
                    ensure!(
                        live_habitats.iter().any(|p| (p[0] - point[0]).hypot(p[1] - point[1]) < 1.),
                        "Habitat position differs"
                    );
                }
            }
            ensure!(!positions.is_empty(), "No live Base Cores");
            if std::env::var_os("LANDMARK_REQUIRE_UNOPENED_MAP").is_some() {
                ensure!(
                    cores.is_empty() && habitats.is_empty() && map_teleporters.is_empty(),
                    "Map markers were already populated"
                );
                ensure!(!teleporters.is_empty(), "No live Teleporters");
            }
            let max_delta = cores
                .iter()
                .map(|p| {
                    positions
                        .iter()
                        .map(|q| (p[0] - q[0]).hypot(p[1] - q[1]))
                        .fold(f64::INFINITY, f64::min)
                })
                .fold(0., f64::max);
            println!(
                "{} live Core positions and {} map Core markers, maximum difference {max_delta:.2} world units",
                positions.len(),
                cores.len()
            );
            println!(
                "{} habitats, {} base cores, {} zipline endpoints in {:.2} ms",
                habitats.len(),
                cores.len(),
                endpoints.len(),
                started.elapsed().as_secs_f64() * 1000.
            );
            ensure!(max_delta <= 100., "Live Core positions do not match map markers");
            Ok(())
        })
    }
}

#[cfg(test)]
mod heading_tests {
    use super::*;

    #[test]
    fn minimap_heading_waits_for_a_first_person_frame_after_drone_use() {
        let camera = |serial| {
            [1, 2].map(|index| StrongStamp {
                basic: ObjectStamp {
                    address: index * 16,
                    index: index as i32,
                    class: 128,
                    name: format!("fixture-{index}"),
                },
                serial,
                name_bits: index,
            })
        };
        let (proof, ready) = first_person_frame(None, Some(camera(1)), 10.);
        assert!(!ready);
        let mut startup = GameplayReadiness::default();
        assert!(!startup.observe(Some(camera(1)), 10., false));
        assert!(!startup.observe(Some(camera(1)), 10.9, false));
        assert!(!startup.observe(Some(camera(2)), 11., false));
        assert!(!startup.observe(None, 11.8, false));
        assert!(!startup.observe(Some(camera(2)), 12., false));
        assert!(!startup.observe(Some(camera(2)), 12.8, true));
        assert!(!startup.observe(Some(camera(2)), 13., false));
        assert!(startup.observe(Some(camera(2)), 14., false));
        assert!(startup.observe(None, 14., false));
        assert!(!startup.observe(Some(camera(2)), 14.5, true));
        assert!(startup.observe(None, 15., false));
        let (proof, ready) = first_person_frame(proof, Some(camera(1)), 10.1);
        assert!(ready);
        let (proof, ready) = first_person_frame(proof, None, 10.2);
        assert!(proof.is_none() && !ready);
        let (proof, ready) = first_person_frame(proof, Some(camera(1)), 10.2);
        assert!(!ready);
        let (proof, ready) = first_person_frame(proof, Some(camera(1)), 10.2);
        assert!(!ready);
        let (proof, ready) = first_person_frame(proof, Some(camera(1)), 10.3);
        assert!(ready);
        let (_, ready) = first_person_frame(proof, Some(camera(2)), 10.4);
        assert!(!ready);
    }
}
