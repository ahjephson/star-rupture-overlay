//! Quartz observations through the current world's active levels and permanent depletion ledger.
use super::{StrongStamp, strong_stamp};
use crate::codex::field;
use anyhow::{Context, Result, ensure};
use jmap::EClassCastFlags as Kind;
use jmap_dumper::{
    containers::FName,
    mem::{Ctx, Ptr},
    objects::{UObject, ZArrayProperty, ZBoolProperty, ZStructProperty},
};
use starrupture_observation_model::compass::{QuartzCave, QuartzStatus};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

type Point = [f64; 3];
const MAX_LEVELS: usize = 1024;
const MAX_ACTORS: usize = 16_384;
const MAX_TOTAL_ACTORS: usize = 131_072;
const LEVELS_PER_REFRESH: usize = 256;
const CLASSES_PER_REFRESH: usize = 1536;
const MARKER_TOLERANCE: f64 = 0.16;

#[derive(Clone, Copy, PartialEq, Eq)]
enum KindOfActor {
    Entrance,
    SpawnBox,
    Marker,
    Ore,
    Ledger,
    Other,
}

#[derive(Default)]
pub(super) struct Reader {
    layout: Option<Layout>,
    level_cursor: u64,
    pub(super) catching_up: bool,
    levels: BTreeMap<u64, Level>,
    classes: HashMap<u64, KindOfActor>,
    ore_fields: Option<(u64, OreFields)>,
    ledger_fields: Option<(u64, LedgerFields)>,
    geometry: BTreeMap<u64, Arc<Geometry>>,
    ore_evidence: OreEvidence,
}

struct Layout {
    levels_at: u64,
    actor_offset: u64,
}

struct Level {
    proof: StrongStamp,
    actors: Vec<u64>,
    checked: usize,
    relevant: Vec<Actor>,
}

struct Actor {
    proof: StrongStamp,
    kind: KindOfActor,
}

#[derive(Clone, Copy)]
struct OreFields {
    data: u64,
    size: usize,
    current: usize,
    maximum: usize,
    depleted: usize,
    mask: u8,
}

#[derive(Clone, Copy)]
struct LedgerFields {
    array: u64,
    stride: usize,
    location: usize,
    revision: u64,
}

enum Geometry {
    Entrance(Point, Point),
    Spawn(Spawn),
    Marker(String, Point),
    Ore(Point),
}

struct Spawn {
    group: String,
    volume: Volume,
    budget: usize,
}

struct Volume {
    extent: Point,
    chain: Vec<Transform>,
}

struct Transform {
    translation: Point,
    axes: [Point; 3],
    scale: Point,
}

impl Transform {
    fn new(translation: Point, [pitch, yaw, roll]: Point, scale: Point) -> Self {
        let (sp, cp) = pitch.to_radians().sin_cos();
        let (sy, cy) = yaw.to_radians().sin_cos();
        let (sr, cr) = roll.to_radians().sin_cos();
        Self {
            translation,
            axes: [
                [cp * cy, cp * sy, sp],
                [sr * sp * cy - cr * sy, sr * sp * sy + cr * cy, -sr * cp],
                [-(cr * sp * cy + sr * sy), cy * sr - cr * sp * sy, cr * cp],
            ],
            scale,
        }
    }

    fn apply(&self, point: Point) -> Point {
        std::array::from_fn(|i| {
            self.translation[i]
                + (0..3).map(|j| self.axes[j][i] * self.scale[j] * point[j]).sum::<f64>()
        })
    }

    fn inverse(&self, point: Point) -> Point {
        std::array::from_fn(|i| {
            (0..3).map(|j| self.axes[i][j] * (point[j] - self.translation[j])).sum::<f64>()
                / self.scale[i]
        })
    }
}

impl Volume {
    fn world(&self, point: Point) -> Point {
        self.chain.iter().fold(point, |point, transform| transform.apply(point))
    }

    fn contains(&self, point: Point) -> bool {
        let point =
            self.chain.iter().rev().fold(point, |point, transform| transform.inverse(point));
        point.iter().zip(self.extent).all(|(value, bound)| value.abs() <= bound)
    }
}

impl Layout {
    async fn bind(ctx: &Ctx, world: u64, persistent: u64, settings: u64) -> Result<Self> {
        let class = object(ctx, world)?.class_private().read().await?.address();
        let property = field(ctx, class, "Levels").await?;
        ensure!(property.element_size().read().await? == 16, "Quartz level array header");
        let inner = array_inner(&property).await?;
        ensure!(
            inner.zfield().cast_flags().await?.contains(Kind::CASTCLASS_FObjectPropertyBase)
                && inner.element_size().read().await? == 8,
            "Quartz level references"
        );
        let levels_at = world + property.offset_internal().read().await? as u64;
        // Actors is native-only. Verify the array against a known actor owned by PersistentLevel.
        let mut verified = None;
        for offset in [0x98, 0xa0, 0xa8, 0xb0, 0x90] {
            if let Ok(actors) = pointers(ctx, persistent + offset, MAX_ACTORS).await
                && actors.contains(&settings)
            {
                let owner = object(ctx, settings)?.outer_private().read().await?;
                ensure!(
                    owner.is_some_and(|owner| owner.address() == persistent),
                    "Quartz level owner"
                );
                // ActorsForGC may also contain WorldSettings. Prefer the full live actor list.
                if verified.is_none_or(|(_, count)| actors.len() > count) {
                    verified = Some((offset, actors.len()));
                }
            }
        }
        Ok(Self {
            levels_at,
            actor_offset: verified.context("Quartz actor list unavailable")?.0,
        })
    }
}

impl Reader {
    fn prioritized_levels(&self, persistent: u64, targets: &[[f64; 2]]) -> Vec<u64> {
        const MAX_PRIORITY_LEVELS: usize = 8;
        if targets.is_empty() {
            return Vec::new();
        }
        let mut scheduled: Vec<_> = self
            .levels
            .iter()
            .filter(|(address, _)| **address != persistent)
            .filter_map(|(&address, level)| {
                let rank = level
                    .relevant
                    .iter()
                    .filter_map(|actor| self.geometry.get(&actor.proof.basic.address))
                    .filter_map(|geometry| priority_rank(geometry, targets))
                    .min_by(compare_priority)?;
                Some((address, rank))
            })
            .collect();
        scheduled.sort_by(|a, b| compare_priority(&a.1, &b.1));
        scheduled.into_iter().take(MAX_PRIORITY_LEVELS).map(|(address, _)| address).collect()
    }

    pub(super) async fn sample(
        &mut self,
        ctx: &Ctx,
        [world, persistent, settings]: [u64; 3],
        owner_offset: u64,
        targets: &[[f64; 2]],
        local_depletion: Option<&crate::ObjectStamp>,
    ) -> Result<Arc<[QuartzCave]>> {
        if self.layout.is_none() {
            self.layout = Some(Layout::bind(ctx, world, persistent, settings).await?);
        }
        let layout = self.layout.as_ref().context("Quartz world layout")?;
        let levels_at = layout.levels_at;
        let active = pointers(ctx, levels_at, MAX_LEVELS).await?;
        ensure!(active.contains(&persistent), "Quartz persistent level inactive");
        self.levels.retain(|address, level| {
            let loaded = active.contains(address);
            if !loaded {
                for actor in &level.relevant {
                    self.geometry.remove(&actor.proof.basic.address);
                }
            }
            loaded
        });
        let priority = self.prioritized_levels(persistent, targets);
        let mut rotating: Vec<_> = active
            .iter()
            .copied()
            .filter(|&address| {
                address != 0 && address != persistent && !priority.contains(&address)
            })
            .collect();
        rotating.sort_unstable();
        rotating.dedup();
        let next = rotating.partition_point(|address| *address <= self.level_cursor);
        let (earlier, later) = rotating.split_at(next);
        let mut remaining = CLASSES_PER_REFRESH;
        let scan_until = std::time::Instant::now() + std::time::Duration::from_millis(50);
        for address in std::iter::once(persistent)
            .chain(priority.iter().copied())
            .chain(later.iter().chain(earlier).copied().take(LEVELS_PER_REFRESH))
        {
            if std::time::Instant::now() >= scan_until {
                break;
            }
            let prioritized = priority.contains(&address);
            if address != persistent && !prioritized {
                self.level_cursor = address;
            }
            if ctx.read::<u64>(address + owner_offset).await.ok() != Some(world) {
                continue;
            }
            let Ok(proof) = strong_stamp(ctx, address).await else {
                continue;
            };
            let Ok(actors) = pointers(ctx, address + layout.actor_offset, MAX_ACTORS).await else {
                continue;
            };
            if address == persistent {
                ensure!(actors.contains(&settings), "Quartz actor list changed layout");
            }
            let level = self.levels.entry(address).or_insert_with(|| Level {
                proof,
                actors: Vec::new(),
                checked: 0,
                relevant: Vec::new(),
            });
            if strong_stamp(ctx, address).await.ok().as_ref() != Some(&level.proof) {
                for actor in &level.relevant {
                    self.geometry.remove(&actor.proof.basic.address);
                }
                self.levels.remove(&address);
                continue;
            }
            if level.actors != actors {
                // Preserve the proven prefix. Unreal appends newly spawned actors and nulls removed slots.
                let prefix = level.actors.iter().zip(&actors).take_while(|(a, b)| a == b).count();
                level.checked = level.checked.min(prefix);
                level.relevant.retain(|actor| {
                    let address = actor.proof.basic.address;
                    let present = actors.contains(&address);
                    if !present {
                        self.geometry.remove(&address);
                    }
                    present
                });
                level.actors = actors;
            }
            let per_level = if address == persistent {
                512
            } else if prioritized {
                48 // Reserve the rest of the batch for round-robin discovery.
            } else {
                128
            };
            let end = (level.checked + remaining.min(per_level)).min(level.actors.len());
            while level.checked < end && std::time::Instant::now() < scan_until {
                let actor = level.actors[level.checked];
                if actor != 0 {
                    let object = object(ctx, actor)?;
                    let class = object.class_private().read().await?;
                    let kind = if let Some(kind) = self.classes.get(&class.address()) {
                        *kind
                    } else {
                        let kind =
                            match class.cast::<UObject>().name_private().read().await?.as_str() {
                                "BP_Cave_ClimbingVeins_C" => KindOfActor::Entrance,
                                "BP_CaveGatherablesSpawnBox_C" => KindOfActor::SpawnBox,
                                "BP_QuartzOreMarker_C" => KindOfActor::Marker,
                                "BP_QuartzOre_C" => KindOfActor::Ore,
                                "CrGatherableSpawnersRepActor" => KindOfActor::Ledger,
                                _ => KindOfActor::Other,
                            };
                        ensure!(self.classes.len() < 8192, "Quartz actor class cache bound");
                        self.classes.insert(class.address(), kind);
                        kind
                    };
                    if kind != KindOfActor::Other
                        && object
                            .outer_private()
                            .read()
                            .await?
                            .is_some_and(|outer| outer.address() == address)
                    {
                        let proof = strong_stamp(ctx, actor).await?;
                        if let Some(previous) = level
                            .relevant
                            .iter_mut()
                            .find(|previous| previous.proof.basic.address == actor)
                        {
                            if previous.proof != proof {
                                self.geometry.remove(&actor);
                                *previous = Actor {
                                    proof,
                                    kind,
                                };
                            }
                        } else {
                            level.relevant.push(Actor {
                                proof,
                                kind,
                            });
                        }
                    }
                }
                level.checked += 1;
                remaining -= 1;
            }
        }
        self.catching_up =
            remaining == 0 || self.levels.values().any(|level| level.checked < level.actors.len());
        if self.levels.values().map(|level| level.actors.len()).sum::<usize>() > MAX_TOTAL_ACTORS {
            self.levels.clear();
            self.geometry.clear();
            anyhow::bail!("Quartz active actor total bound");
        }
        let mut entrances = Vec::new();
        let mut spawns = Vec::new();
        let mut markers = Vec::new();
        let mut ore = Vec::new();
        let mut mined_ore = Vec::new();
        let mut ledger = None;
        let mut ledger_ambiguous = false;
        let mut relevant_levels = Vec::new();
        for address in priority
            .iter()
            .copied()
            .chain(self.levels.keys().copied().filter(|address| !priority.contains(address)))
        {
            let level = &self.levels[&address];
            if level.relevant.is_empty()
                || ctx.read::<u64>(address + owner_offset).await.ok() != Some(world)
                || strong_stamp(ctx, address).await.ok().as_ref() != Some(&level.proof)
            {
                continue;
            }
            let Ok(actors) = pointers(ctx, address + layout.actor_offset, MAX_ACTORS).await else {
                continue;
            };
            relevant_levels.push(address);
            for actor in &level.relevant {
                let at = actor.proof.basic.address;
                if !actors.contains(&at)
                    || strong_stamp(ctx, at).await.ok().as_ref() != Some(&actor.proof)
                    || !object(ctx, at)?
                        .outer_private()
                        .read()
                        .await?
                        .is_some_and(|owner| owner.address() == address)
                {
                    continue;
                }
                let class = actor.proof.basic.class;
                if actor.kind == KindOfActor::Ledger {
                    ledger_ambiguous |= ledger.replace((at, class)).is_some();
                    continue;
                }
                if let std::collections::btree_map::Entry::Vacant(entry) = self.geometry.entry(at)
                    && let Ok(geometry) = geometry(ctx, at, class, actor.kind).await
                {
                    ensure!(
                        strong_stamp(ctx, at).await? == actor.proof,
                        "Quartz geometry allocation changed"
                    );
                    entry.insert(Arc::new(geometry));
                }
                let Some(geometry) = self.geometry.get(&at) else {
                    continue;
                };
                match geometry.as_ref() {
                    Geometry::Entrance(center, entrance) => entrances.push((*center, *entrance)),
                    Geometry::Spawn(_) => spawns.push(geometry.clone()),
                    Geometry::Marker(_, point) => markers.push((geometry.clone(), *point)),
                    Geometry::Ore(position) => {
                        if self.ore_fields.is_none_or(|(previous, _)| previous != class) {
                            self.ore_fields = OreFields::bind(ctx, class)
                                .await
                                .ok()
                                .map(|fields| (class, fields));
                        }
                        if let Some((_, fields)) = self.ore_fields {
                            match fields.status(ctx, at).await.unwrap_or(QuartzStatus::Unknown) {
                                QuartzStatus::Remaining => ore.push(*position),
                                QuartzStatus::Depleted => mined_ore.push(*position),
                                QuartzStatus::Unknown => {}
                            }
                        }
                    }
                }
                ensure!(
                    strong_stamp(ctx, at).await? == actor.proof,
                    "Quartz actor changed during read"
                );
            }
        }
        let depleted = if let Some((at, class)) = ledger.filter(|_| !ledger_ambiguous) {
            if self.ledger_fields.is_none_or(|(previous, _)| previous != class) {
                self.ledger_fields =
                    LedgerFields::bind(ctx, class).await.ok().map(|fields| (class, fields));
            }
            if let Some((_, fields)) = self.ledger_fields {
                fields.read(ctx, at).await.ok()
            } else {
                None
            }
        } else {
            None
        };
        let depleted = match (depleted, local_depletion) {
            (None, Some(subsystem)) => local_depletion_points(ctx, world, subsystem).await.ok(),
            (replicated, _) => replicated,
        };
        let still_active = pointers(ctx, levels_at, MAX_LEVELS).await?;
        ensure!(
            relevant_levels.iter().all(|address| still_active.contains(address)),
            "Quartz observation levels changed"
        );
        let mut caves = Vec::new();
        for (center, entrance) in entrances {
            let mut matching = spawns.iter().filter_map(|geometry| match geometry.as_ref() {
                Geometry::Spawn(spawn) if spawn.volume.contains(center) => Some(spawn),
                _ => None,
            });
            let status = matching.next().filter(|_| matching.next().is_none()).map_or(
                QuartzStatus::Unknown,
                |spawn| {
                    let points: Vec<_> = markers.iter().filter(|(geometry, _)| {
                        matches!(geometry.as_ref(), Geometry::Marker(group, _) if *group == spawn.group)
                    }).map(|(_, point)| *point).collect();
                    self.ore_evidence.status(&points, spawn.budget, &ore, &mined_ore, depleted.as_deref())
                },
            );
            caves.push(QuartzCave {
                entrance: [entrance[0], entrance[1]],
                status,
            });
        }
        Ok(caves.into())
    }
}

fn priority_rank(geometry: &Geometry, targets: &[[f64; 2]]) -> Option<(usize, f64)> {
    // Cave entrances, spawn boxes and ore can be owned by different nearby streaming levels.
    const NEAR_ENTRANCE_WORLD_UNITS: f64 = 12_000.;
    let [x, y, _] = match geometry {
        Geometry::Entrance(_, top) => *top,
        Geometry::Spawn(spawn) => spawn.volume.world([0.; 3]),
        Geometry::Marker(_, point) | Geometry::Ore(point) => *point,
    };
    targets.iter().enumerate().find_map(|(index, &[target_x, target_y])| {
        let distance = (x - target_x).hypot(y - target_y);
        (distance <= NEAR_ENTRANCE_WORLD_UNITS).then_some((index, distance))
    })
}

fn compare_priority(a: &(usize, f64), b: &(usize, f64)) -> std::cmp::Ordering {
    a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1))
}

#[derive(Default)]
struct OreEvidence {
    // A ledger entry that coexisted with live ore cannot establish that the observed node was mined.
    live_markers: HashMap<[u64; 3], bool>,
}

impl OreEvidence {
    fn status(
        &mut self,
        points: &[Point],
        budget: usize,
        ore: &[Point],
        mined_ore: &[Point],
        ledger: Option<&[Point]>,
    ) -> QuartzStatus {
        const MAX_REMEMBERED_MARKERS: usize = 4096;
        let belongs = |target: Point, point: Point| {
            let near = |p: Point| {
                target.into_iter().zip(p).map(|(a, b)| (a - b).powi(2)).sum::<f64>()
                    <= MARKER_TOLERANCE.powi(2)
            };
            near(point) && points.iter().filter(|&&p| near(p)).count() == 1
        };
        let mut remaining = false;
        let mut exhausted = 0;
        for &point in points {
            let key = point.map(f64::to_bits);
            let recorded = ledger.map(|entries| entries.iter().any(|&entry| belongs(entry, point)));
            if ore.iter().any(|&node| belongs(node, point)) {
                remaining = true;
                if let Some(conflict) = self.live_markers.get_mut(&key) {
                    if let Some(recorded) = recorded {
                        *conflict = recorded;
                    }
                } else if self.live_markers.len() < MAX_REMEMBERED_MARKERS {
                    self.live_markers.insert(key, recorded == Some(true));
                }
            } else if let Some(&conflict) = self.live_markers.get(&key) {
                let mined = mined_ore.iter().any(|&node| belongs(node, point));
                if mined || (recorded == Some(true) && !conflict) {
                    self.live_markers.remove(&key);
                    exhausted += usize::from(recorded == Some(true));
                } else {
                    remaining = true;
                    if recorded == Some(false) {
                        self.live_markers.insert(key, false);
                    }
                }
            } else {
                exhausted += usize::from(recorded == Some(true));
            }
        }
        if remaining {
            QuartzStatus::Remaining
        } else if exhausted > 0 && exhausted >= budget {
            QuartzStatus::Depleted
        } else {
            QuartzStatus::Unknown
        }
    }
}

async fn geometry(ctx: &Ctx, at: u64, class: u64, kind: KindOfActor) -> Result<Geometry> {
    Ok(match kind {
        KindOfActor::Entrance => {
            let trigger = volume(ctx, at, class, "LadderTrigger").await?;
            Geometry::Entrance(trigger.world([0.; 3]), trigger.world([0., 0., trigger.extent[2]]))
        }
        KindOfActor::SpawnBox => Geometry::Spawn(spawn(ctx, at, class).await?),
        KindOfActor::Marker => {
            Geometry::Marker(group(ctx, at).await?, root_position(ctx, at, class).await?)
        }
        KindOfActor::Ore => Geometry::Ore(root_position(ctx, at, class).await?),
        _ => anyhow::bail!("Actor has no quartz geometry"),
    })
}

async fn group(ctx: &Ctx, at: u64) -> Result<String> {
    let label = object(ctx, at)?.name_private().read().await?;
    let (_, fields) = label.split_once("_UAID_").context("Quartz actor instance identity")?;
    let id = fields.split('_').nth(1).context("Quartz authored group")?;
    ensure!(
        id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "Quartz authored group identity"
    );
    Ok(id.to_owned())
}

async fn spawn(ctx: &Ctx, at: u64, class: u64) -> Result<Spawn> {
    let budget: i32 = ctx
        .read(at + offset(ctx, class, "QuartzPointsCount", Kind::CASTCLASS_FIntProperty, 4).await?)
        .await?;
    ensure!((1..=64).contains(&budget), "Quartz point budget");
    Ok(Spawn {
        group: group(ctx, at).await?,
        volume: volume(ctx, at, class, "Box").await?,
        budget: budget as usize,
    })
}

async fn volume(ctx: &Ctx, at: u64, class: u64, field_name: &str) -> Result<Volume> {
    let component = at + offset(ctx, class, field_name, Kind::CASTCLASS_FObjectProperty, 8).await?;
    let address: u64 = ctx.read(component).await?;
    let proof = strong_stamp(ctx, address).await?;
    let extent_at = address
        + offset(ctx, proof.basic.class, "BoxExtent", Kind::CASTCLASS_FStructProperty, 24).await?;
    let extent = vector(ctx, extent_at).await?;
    ensure!(extent.iter().all(|&x| x > 0. && x < 1e5), "Quartz volume extent");
    let chain = transforms(ctx, at, address).await?;
    ensure!(
        ctx.read::<u64>(component).await? == address && strong_stamp(ctx, address).await? == proof,
        "Quartz volume changed"
    );
    Ok(Volume {
        extent,
        chain,
    })
}

async fn root_position(ctx: &Ctx, at: u64, class: u64) -> Result<Point> {
    let root = at + offset(ctx, class, "RootComponent", Kind::CASTCLASS_FObjectProperty, 8).await?;
    let address: u64 = ctx.read(root).await?;
    let chain = transforms(ctx, at, address).await?;
    ensure!(ctx.read::<u64>(root).await? == address, "Quartz root changed");
    Ok(chain.iter().fold([0.; 3], |point, transform| transform.apply(point)))
}

async fn transforms(ctx: &Ctx, actor: u64, mut address: u64) -> Result<Vec<Transform>> {
    let mut chain = Vec::new();
    while address != 0 {
        ensure!(chain.len() < 8, "Quartz transform ancestry bound");
        let proof = strong_stamp(ctx, address).await?;
        ensure!(
            object(ctx, address)?
                .outer_private()
                .read()
                .await?
                .is_some_and(|owner| owner.address() == actor),
            "Quartz component belongs to another actor"
        );
        let class = proof.basic.class;
        let attach = address
            + offset(ctx, class, "AttachParent", Kind::CASTCLASS_FObjectProperty, 8).await?;
        let parent: u64 = ctx.read(attach).await?;
        if parent != 0 {
            let name =
                offset(ctx, class, "AttachSocketName", Kind::CASTCLASS_FNameProperty, 8).await?;
            ensure!(
                Ptr::<FName>::new(address + name, ctx.clone())?.read().await? == "None",
                "Quartz component socket transform"
            );
            for name in ["bAbsoluteLocation", "bAbsoluteRotation", "bAbsoluteScale"] {
                let (byte, mask) = boolean(ctx, class, name).await?;
                ensure!(
                    ctx.read::<u8>(address + byte).await? & mask == 0,
                    "Quartz absolute component transform"
                );
            }
        }
        let translation = vector(
            ctx,
            address
                + offset(ctx, class, "RelativeLocation", Kind::CASTCLASS_FStructProperty, 24)
                    .await?,
        )
        .await?;
        let rotation = vector(
            ctx,
            address
                + offset(ctx, class, "RelativeRotation", Kind::CASTCLASS_FStructProperty, 24)
                    .await?,
        )
        .await?;
        let scale = vector(
            ctx,
            address
                + offset(ctx, class, "RelativeScale3D", Kind::CASTCLASS_FStructProperty, 24)
                    .await?,
        )
        .await?;
        ensure!(
            scale.iter().all(|x| (1e-6..=1024.).contains(&x.abs()))
                && strong_stamp(ctx, address).await? == proof
                && ctx.read::<u64>(attach).await? == parent,
            "Quartz component changed"
        );
        chain.push(Transform::new(translation, rotation, scale));
        address = parent;
    }
    ensure!(!chain.is_empty(), "Quartz component unavailable");
    Ok(chain)
}

impl OreFields {
    async fn bind(ctx: &Ctx, class: u64) -> Result<Self> {
        let property = field(ctx, class, "OreData").await?;
        let (data, size, ty) = structure(&property, "CrOreRuntimeData").await?;
        ensure!(
            size <= 64
                && property.property_flags().read().await?.contains(jmap::EPropertyFlags::CPF_Net),
            "Quartz replicated ore data"
        );
        let current = offset(ctx, ty, "CurrentResourceCount", Kind::CASTCLASS_FIntProperty, 4)
            .await? as usize;
        let maximum =
            offset(ctx, ty, "MaxResourceCount", Kind::CASTCLASS_FIntProperty, 4).await? as usize;
        let (depleted, mask) = boolean(ctx, ty, "bIsDepleted").await?;
        let depleted = depleted as usize;
        ensure!(
            current + 4 <= size && maximum + 4 <= size && depleted < size,
            "Quartz ore field bound"
        );
        Ok(Self {
            data,
            size,
            current,
            maximum,
            depleted,
            mask,
        })
    }

    async fn status(self, ctx: &Ctx, at: u64) -> Result<QuartzStatus> {
        let mut data = [0; 64];
        let data = &mut data[..self.size];
        ctx.read_buf(at + self.data, data).await?;
        super::landmarks::stable_payload(ctx, at + self.data, data).await?;
        let count = i32_at(data, self.current);
        let maximum = i32_at(data, self.maximum);
        Ok(if data[self.depleted] & self.mask != 0 && count == 0 && maximum > 0 {
            QuartzStatus::Depleted
        } else if count > 0 && count <= maximum && data[self.depleted] & self.mask == 0 {
            QuartzStatus::Remaining
        } else {
            QuartzStatus::Unknown
        })
    }
}

impl LedgerFields {
    async fn bind(ctx: &Ctx, class: u64) -> Result<Self> {
        let property = field(ctx, class, "RepPermanentDepletedGatherables").await?;
        let (base, len, container) =
            structure(&property, "CrRepPermanentDepletedGatherablesContainer").await?;
        ensure!(
            property.property_flags().read().await?.contains(jmap::EPropertyFlags::CPF_Net),
            "Quartz replicated ledger"
        );
        let array = field(ctx, container, "RepPermanentDepletedGatherables").await?;
        ensure!(array.element_size().read().await? == 16, "Quartz ledger array header");
        let inner = array_inner(&array).await?;
        let (_, stride, ty) = structure(&inner, "CrRepPermanentDepletedGatherableData").await?;
        let location =
            offset(ctx, ty, "Location", Kind::CASTCLASS_FStructProperty, 24).await? as usize;
        let array = array.offset_internal().read().await? as u64;
        let revision =
            offset(ctx, container, "ArrayReplicationKey", Kind::CASTCLASS_FIntProperty, 4).await?;
        ensure!(
            stride <= 128
                && location + 24 <= stride
                && array as usize + 16 <= len
                && revision as usize + 4 <= len,
            "Quartz ledger field bounds"
        );
        Ok(Self {
            array: base + array,
            stride,
            location,
            revision: base + revision,
        })
    }

    async fn read(self, ctx: &Ctx, at: u64) -> Result<Vec<Point>> {
        let proof = strong_stamp(ctx, at).await?;
        let revision: i32 = ctx.read(at + self.revision).await?;
        let data = array_bytes(ctx, at + self.array, self.stride, 4096).await?;
        ensure!(
            ctx.read::<i32>(at + self.revision).await? == revision
                && strong_stamp(ctx, at).await? == proof,
            "Quartz ledger changed"
        );
        data.chunks_exact(self.stride)
            .map(|row| coordinates(&row[self.location..self.location + 24]))
            .collect()
    }
}

async fn local_depletion_points(
    ctx: &Ctx,
    world: u64,
    subsystem: &crate::ObjectStamp,
) -> Result<Vec<Point>> {
    const ELEMENTS: u64 = 0x250;
    const LOCATION_REF_SIZE: usize = 80;
    const INLINE_LOCATIONS: usize = 16;
    const INLINE_BYTES: usize = LOCATION_REF_SIZE * INLINE_LOCATIONS;
    const NODE_SIZE: usize = INLINE_BYTES + 16;
    const MAX_NODES: usize = 1024;
    const MAX_LOCATIONS: usize = 4096;

    // The standalone 0.4.1 build keeps permanent GatherableLocationRef entries in an
    // octree. Each node has room for 16 inline entries and spills larger buckets to the heap.
    let at = subsystem.address;
    let proof = strong_stamp(ctx, at).await?;
    ensure!(
        proof.basic == *subsystem
            && object(ctx, at)?
                .outer_private()
                .read()
                .await?
                .is_some_and(|owner| owner.address() == world),
        "Local quartz ledger owner changed"
    );
    let class = Ptr::<jmap_dumper::objects::UStruct>::new(subsystem.class, ctx.clone())?;
    ensure!(
        (1504..=4096).contains(&class.properties_size().read().await?)
            && crate::path(ctx, subsystem.class).await? == super::super::GATHERABLE_SUBSYSTEM,
        "Local quartz ledger class"
    );
    let nodes_at = at + ELEMENTS;
    let nodes = array_bytes(ctx, nodes_at, NODE_SIZE, MAX_NODES).await?;
    let mut points = Vec::new();
    for node in nodes.as_chunks::<NODE_SIZE>().0 {
        let data = super::landmarks::u64_at(node, INLINE_BYTES);
        let count = super::landmarks::u32_at(node, INLINE_BYTES + 8) as usize;
        let capacity = super::landmarks::u32_at(node, INLINE_BYTES + 12) as usize;
        ensure!(
            count <= capacity && capacity <= MAX_LOCATIONS && points.len() + count <= MAX_LOCATIONS,
            "Local quartz ledger bucket bounds"
        );
        let spilled;
        let rows = if data == 0 {
            ensure!(capacity <= INLINE_LOCATIONS, "Local quartz inline bucket capacity");
            &node[..count * LOCATION_REF_SIZE]
        } else {
            ensure!(data.is_multiple_of(8), "Local quartz heap bucket alignment");
            spilled = {
                let mut bytes = vec![0; count * LOCATION_REF_SIZE];
                if !bytes.is_empty() {
                    ctx.read_buf(data, &mut bytes).await?;
                    super::landmarks::stable_payload(ctx, data, &bytes).await?;
                }
                bytes
            };
            &spilled
        };
        for row in rows.as_chunks::<LOCATION_REF_SIZE>().0 {
            points.push(coordinates(&row[..24])?);
        }
    }
    ensure!(
        array_bytes(ctx, nodes_at, NODE_SIZE, MAX_NODES).await? == nodes
            && strong_stamp(ctx, at).await? == proof
            && object(ctx, at)?
                .outer_private()
                .read()
                .await?
                .is_some_and(|owner| owner.address() == world),
        "Local quartz ledger changed"
    );
    Ok(points)
}

fn object(ctx: &Ctx, at: u64) -> Result<Ptr<UObject>> {
    Ptr::new(at, ctx.clone())
}

async fn offset(ctx: &Ctx, class: u64, name: &str, kind: Kind, size: i32) -> Result<u64> {
    let property = field(ctx, class, name).await?;
    ensure!(
        property.element_size().read().await? == size
            && property.zfield().cast_flags().await?.contains(kind),
        "Unexpected quartz field type for {name}"
    );
    Ok(property.offset_internal().read().await? as u64)
}

async fn boolean(ctx: &Ctx, class: u64, name: &str) -> Result<(u64, u8)> {
    let p = field(ctx, class, name).await?;
    ensure!(
        p.zfield().cast_flags().await?.contains(Kind::CASTCLASS_FBoolProperty)
            && p.element_size().read().await? == 1,
        "Unexpected quartz boolean type"
    );
    let flag = p.cast::<ZBoolProperty>();
    let mask = flag.field_mask().read().await?;
    ensure!(mask != 0, "Quartz boolean mask");
    Ok((
        p.offset_internal().read().await? as u64 + u64::from(flag.byte_offset_().read().await?),
        mask,
    ))
}

async fn structure(
    property: &Ptr<jmap_dumper::objects::ZProperty>,
    name: &str,
) -> Result<(u64, usize, u64)> {
    ensure!(
        property.zfield().cast_flags().await?.contains(Kind::CASTCLASS_FStructProperty),
        "Expected quartz struct"
    );
    let ty = property.cast::<ZStructProperty>().struct_().read().await?;
    ensure!(ty.cast::<UObject>().name_private().read().await? == name, "Unexpected quartz struct");
    let size = usize::try_from(property.element_size().read().await?)?;
    ensure!(size > 0, "Quartz struct size");
    Ok((property.offset_internal().read().await? as u64, size, ty.address()))
}

async fn array_inner(
    p: &Ptr<jmap_dumper::objects::ZProperty>,
) -> Result<Ptr<jmap_dumper::objects::ZProperty>> {
    ensure!(
        p.zfield().cast_flags().await?.contains(Kind::CASTCLASS_FArrayProperty),
        "Expected quartz array"
    );
    p.cast::<ZArrayProperty>().inner().read().await
}

async fn pointers(ctx: &Ctx, at: u64, limit: usize) -> Result<Vec<u64>> {
    Ok(array_bytes(ctx, at, 8, limit)
        .await?
        .as_chunks::<8>()
        .0
        .iter()
        .copied()
        .map(u64::from_le_bytes)
        .collect())
}

async fn array_bytes(ctx: &Ctx, at: u64, stride: usize, limit: usize) -> Result<Vec<u8>> {
    let header = super::landmarks::bytes::<16>(ctx, at).await?;
    let data = super::landmarks::u64_at(&header, 0);
    let count = super::landmarks::u32_at(&header, 8) as usize;
    let capacity = super::landmarks::u32_at(&header, 12) as usize;
    ensure!(
        count <= limit
            && count <= capacity
            && capacity <= 2 * limit
            && (count == 0 || (data != 0 && data.is_multiple_of(8))),
        "Quartz array bounds"
    );
    let mut bytes = vec![0; count * stride];
    if count > 0 {
        ctx.read_buf(data, &mut bytes).await?;
        super::landmarks::stable_payload(ctx, data, &bytes).await?;
    }
    ensure!(super::landmarks::bytes::<16>(ctx, at).await? == header, "Quartz array changed");
    Ok(bytes)
}

async fn vector(ctx: &Ctx, address: u64) -> Result<Point> {
    let raw = super::landmarks::bytes::<24>(ctx, address).await?;
    super::landmarks::stable_payload(ctx, address, &raw).await?;
    coordinates(&raw)
}

fn coordinates(data: &[u8]) -> Result<Point> {
    let point = std::array::from_fn(|i| f64::from_bits(super::landmarks::u64_at(data, 8 * i)));
    ensure!(point.iter().all(|x| x.is_finite() && x.abs() <= 1e7), "Quartz coordinate bound");
    Ok(point)
}

fn i32_at(data: &[u8], offset: usize) -> i32 {
    i32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_spawns_and_partial_depletion_do_not_claim_an_empty_cave() {
        let a = [0., 0., 0.];
        let b = [200., 0., 0.];
        let c = [400., 0., 0.];
        let alternatives = [a, b, c];
        let status = |points: &[Point], budget, ore: &[Point], ledger: &[Point]| {
            OreEvidence::default().status(points, budget, ore, &[], Some(ledger))
        };
        assert_eq!(status(&alternatives, 2, &[], &[]), QuartzStatus::Unknown);
        assert_eq!(status(&alternatives, 2, &[], &[a, a]), QuartzStatus::Unknown);
        assert_eq!(status(&alternatives, 2, &[c], &[a]), QuartzStatus::Remaining);
        assert_eq!(status(&alternatives, 2, &[], &[a, b]), QuartzStatus::Depleted);
        assert_eq!(status(&alternatives, 2, &[c], &[a, b]), QuartzStatus::Remaining);
        assert_eq!(status(&alternatives, 5, &[], &[a, b, c]), QuartzStatus::Unknown);
        assert_eq!(status(&alternatives, 2, &[[0., 0., 10.]], &[]), QuartzStatus::Unknown);
    }

    #[test]
    fn streaming_out_keeps_observed_ore_until_that_node_is_mined() {
        use QuartzStatus::{Depleted, Remaining};
        let a = [0., 0., 0.];
        let b = [200., 0., 0.];
        let c = [400., 0., 0.];
        let points = [a, b, c];
        let mut evidence = OreEvidence::default();

        assert_eq!(evidence.status(&points, 2, &[c], &[], Some(&[a, b])), Remaining);
        assert_eq!(evidence.status(&points, 2, &[], &[], Some(&[a, b])), Remaining);
        assert_eq!(evidence.status(&points, 2, &[], &[], None), Remaining);
        assert_eq!(evidence.status(&points, 2, &[], &[], Some(&[a, b, c])), Depleted);

        assert_eq!(evidence.status(&points, 2, &[c], &[], Some(&[a, c])), Remaining);
        assert_eq!(evidence.status(&points, 2, &[], &[], Some(&[a, c])), Remaining);
        assert_eq!(evidence.status(&points, 2, &[], &[c], Some(&[a, c])), Depleted);
    }

    #[test]
    fn discovery_checks_known_levels_near_the_closest_visible_entrance_first() {
        let targets = [[0., 0.], [17_000., 0.]];
        let near_first = Geometry::Ore([4_000., 0., 100.]);
        let near_second = Geometry::Ore([17_000., 0., 200.]);
        let outside = Geometry::Ore([32_000., 0., 100.]);
        assert_eq!(priority_rank(&near_first, &targets), Some((0, 4_000.)));
        assert_eq!(priority_rank(&near_second, &targets), Some((1, 0.)));
        assert_eq!(priority_rank(&outside, &targets), None);
        assert!(compare_priority(&(0, 4_000.), &(1, 0.)).is_lt());
    }

    #[test]
    fn a_rotated_scaled_volume_maps_the_entrance_and_checks_containment() {
        let box_volume = Volume {
            extent: [2., 1., 4.],
            chain: vec![Transform::new([10., 20., 30.], [0., 90., 0.], [2., 1., 1.])],
        };
        assert_eq!(box_volume.world([0., 0., 4.]), [10., 20., 34.]);
        assert!(box_volume.contains([10., 23., 30.]));
        assert!(!box_volume.contains([13., 20., 30.]));
    }
}
