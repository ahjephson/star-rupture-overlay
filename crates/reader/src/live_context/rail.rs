//! Bounded logistics trace for an aimed logistics rail.
use super::{Bindings, StrongStamp, strong_stamp};
use crate::live_context::rail_layout;
use crate::{Identity, RuntimeCache, path};
use anyhow::{Context, Result, ensure};
use jmap_dumper::mem::Ctx;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    path::Path,
    time::{Duration, Instant},
};

use super::landmarks::core_positions::lookup;
use starrupture_observation_model::codex::asset_id;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    Recipe(String),
    Filter(Vec<String>),
    Cargo(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildingEndpoint {
    pub custom_name: Option<String>,
    pub placement: Option<String>,
    pub storage: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trace {
    pub sources: Vec<Source>,
    pub destination_requirements: Vec<Source>,
    pub unconfigured_source: bool,
    pub source_unresolved: bool,
    pub destination_unresolved: bool,
    pub source_endpoint: Option<BuildingEndpoint>,
    pub destination_endpoints: Vec<BuildingEndpoint>,
    pub additional_destinations: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Trace(Trace),
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub delay: Duration,
    pub show_endpoint_names: bool,
}

#[derive(Clone)]
pub struct Observation {
    pub options: Options,
    pub status: Option<Status>,
}

#[derive(Default)]
struct Walk {
    sources: BTreeSet<Source>,
    endpoints: BTreeMap<u64, bool>,
    unconfigured: bool,
    selection_unresolved: bool,
    failed: bool,
}

#[derive(Clone, Copy)]
enum Direction {
    Upstream,
    Downstream,
}

impl Direction {
    fn ports(self) -> (u8, u8) {
        match self {
            Self::Upstream => (OUTPUT, INPUT),
            Self::Downstream => (INPUT, OUTPUT),
        }
    }
}

const INPUT: u8 = 1;
const OUTPUT: u8 = 2;
const RAIL_PREFIX: &str = "/Game/Chimera/Buildings/DroneConnections/DroneRail/";
const MAX_RAILS: usize = 96;
const MAX_NAMED_DESTINATIONS: usize = 5;
const MAX_ITEMS: usize = 8;

#[derive(Debug)]
pub(crate) struct LayoutUnavailable(anyhow::Error);

impl std::fmt::Display for LayoutUnavailable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{:#}", self.0)
    }
}

impl std::error::Error for LayoutUnavailable {}

macro_rules! rail_debug {
    ($($arg:tt)*) => {
        #[cfg(test)]
        if std::env::var_os("OVERLAY_RAIL_PROBE").is_some() {
            eprintln!($($arg)*);
        }
    };
}

#[derive(Default)]
struct Node {
    ends: Option<[(u32, u64); 2]>,
    sockets: Vec<Socket>,
    source: Option<Source>,
    selection_unresolved: bool,
    building: bool,
    passes_through: bool,
    cargo_receiver: bool,
    cargo_sender: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Socket {
    rail: u64,
    role: u8,
    lane: Option<u32>,
}

impl Socket {
    fn decode(row: [u8; 80]) -> Self {
        let pair = u32_at(&row, 64);
        Self {
            rail: u64_at(&row, 56),
            role: row[48],
            lane: (pair != 0 && pair != u32::MAX).then_some(pair),
        }
    }
}

#[derive(Clone, Copy)]
enum ColumnKind {
    Spline,
    Sockets,
    Craft,
    Inventory,
    CargoReceiver,
    CargoEndpoint,
}

#[derive(Clone, Copy)]
enum ReadKind {
    Rail,
    Sockets,
    Source,
}

struct Column {
    index: u32,
    ty: u64,
    kind: ColumnKind,
    stride: u64,
}

struct Entry {
    actor: StrongStamp,
    at: Instant,
    status: Status,
}

pub(crate) struct Reader {
    mass: StrongStamp,
    world: u64,
    state_offset: u64,
    target_offsets: [u64; 2],
    persistent: StrongStamp,
    building_names: Option<StrongStamp>,
    columns: HashMap<u64, Vec<Column>>,
    classes: HashMap<u64, (StrongStamp, bool)>,
    cached: Option<Entry>,
    aimed: Option<(StrongStamp, Instant, Options)>,
}

impl Reader {
    pub(crate) async fn bind(
        ctx: &Ctx,
        base: &RuntimeCache,
        directory: &Path,
        world: u64,
        identity: &Identity,
    ) -> Result<Self> {
        let record =
            crate::cache::read_json::<Bindings>(&directory.join("live-context.json"), 65536)?;
        record.validate(identity)?;
        ensure!(record.world.address == world);
        let target_offsets = rail_layout::validate(&record).map_err(LayoutUnavailable)?;
        ensure!(strong_stamp(ctx, base.controller.address).await?.basic == base.controller);
        let state_offset = record.offset("Engine.World", "GameState")?;
        let binding = record.core_positions.as_ref().context("World Mass binding unavailable")?;
        let persistent = strong_stamp(ctx, binding.persistent.address).await?;
        ensure!(
            persistent.basic == binding.persistent
                && ctx.read::<u64>(binding.persistent.address + 32).await? == world
        );
        let mass = strong_stamp(ctx, binding.mass.address).await?;
        ensure!(
            mass.basic == binding.mass
                && ctx.read::<u64>(binding.mass.address + 32).await? == world
        );
        let building_names = if rail_layout::building_names_valid(&record)
            && let Some(binding) = record.building_names
            && let Ok(names) = strong_stamp(ctx, binding.address).await
            && names.basic == binding
            && ctx.read::<u64>(binding.address + 32).await.ok() == Some(world)
        {
            Some(names)
        } else {
            None
        };
        Ok(Self {
            mass,
            world,
            state_offset,
            target_offsets,
            persistent,
            building_names,
            columns: HashMap::new(),
            classes: HashMap::new(),
            cached: None,
            aimed: None,
        })
    }

    pub(crate) fn clear_target(&mut self) {
        self.aimed = None;
        self.cached = None;
    }

    pub(crate) fn suspend(&mut self) {
        if self.cached.is_none() {
            self.clear_target();
        }
    }

    pub(crate) async fn sample(
        &mut self,
        ctx: &Ctx,
        base: &RuntimeCache,
        options: Options,
    ) -> Result<Option<Status>> {
        let controller = base.controller.address;
        let actor = match self.target(ctx, controller).await {
            Ok(Some(actor)) => actor,
            result => {
                self.clear_target();
                return result.map(|_| None);
            }
        };
        let Some((_, since, _)) = self
            .aimed
            .as_ref()
            .filter(|(current, _, previous)| current == &actor && *previous == options)
        else {
            self.clear_target();
            self.aimed = Some((actor, Instant::now(), options));
            return Ok(None);
        };
        if since.elapsed() < options.delay {
            return Ok(None);
        }
        if let Some(entry) = &self.cached
            && entry.actor == actor
            && entry.at.elapsed() < Duration::from_millis(650)
        {
            return Ok(Some(entry.status.clone()));
        }
        let mass = self.mass.basic.address;
        let status =
            match self.read_status(ctx, controller, &actor, options.show_endpoint_names).await {
                Ok(status) => status,
                Err(error) => {
                    rail_debug!("Rail status withheld: {error:#}");
                    let _ = error;
                    if self.target(ctx, controller).await?.as_ref() != Some(&actor)
                        || ctx.read::<u64>(mass + 32).await? != self.world
                        || strong_stamp(ctx, mass).await? != self.mass
                    {
                        self.clear_target();
                        return Ok(None);
                    }
                    Status::Error
                }
            };
        self.cached = Some(Entry {
            actor,
            at: Instant::now(),
            status: status.clone(),
        });
        Ok(Some(status))
    }

    #[cfg(test)]
    pub(super) async fn probe_links(&mut self, ctx: &Ctx, base: &RuntimeCache) -> Result<()> {
        let controller = base.controller.address;
        let actor = self.target(ctx, controller).await?.context("Aim changed")?;
        ensure!(
            self.cached.as_ref().is_some_and(|entry| entry.actor == actor),
            "Aim changed since the rail result"
        );
        let mass = self.mass.basic.address;
        let manager: u64 = ctx.read(mass + 0x38).await?;
        let address = actor.basic.address;
        let component = strong_stamp(ctx, ctx.read(address + 760).await?).await?;
        ensure!(
            path(ctx, component.basic.class).await?
                == "/Script/ChimeraMassCommon.CrMassActorComponent"
                && ctx.read::<u64>(component.basic.address + 32).await? == address,
            "Rail component changed"
        );
        let handle: u64 = ctx.read(component.basic.address + 200).await?;
        let rail_id = self.entity_id(ctx, handle).await?;
        let mut lines = vec![format!("Target rail entity {rail_id}")];
        for (side, endpoint) in
            ["upstream", "downstream"].into_iter().zip(self.endpoints(ctx, manager, handle).await?)
        {
            let Some(endpoint) = endpoint else {
                lines.push(format!("{side}: no endpoint"));
                continue;
            };
            let entity = self.entity_id(ctx, endpoint.handle).await?;
            let row = EntityRow::read(ctx, manager, endpoint.handle).await?;
            let placement = row.building_placement(ctx).await?;
            lines.push(format!("{side}: entity {entity}, placement {placement:?}"));
            for (index, socket) in endpoint.sockets.iter().enumerate() {
                let connected = if socket.rail == 0 {
                    None
                } else {
                    Some(self.entity_id(ctx, socket.rail).await?)
                };
                lines.push(format!(
                    "  socket {index}: input={} output={} lane={:?} rail={connected:?}",
                    socket.role & INPUT != 0,
                    socket.role & OUTPUT != 0,
                    socket.lane
                ));
            }
            ensure!(EntityRow::read(ctx, manager, endpoint.handle).await? == row, "Endpoint moved");
            let sockets =
                self.node(ctx, manager, endpoint.handle, ReadKind::Sockets).await?.sockets;
            ensure!(sockets == endpoint.sockets, "Endpoint sockets changed");
        }
        ensure!(
            self.target(ctx, controller).await?.as_ref() == Some(&actor)
                && ctx.read::<u64>(address + 760).await? == component.basic.address
                && ctx.read::<u64>(component.basic.address + 200).await? == handle
                && strong_stamp(ctx, component.basic.address).await? == component
                && ctx.read::<u64>(mass + 0x38).await? == manager
                && ctx.read::<u64>(mass + 32).await? == self.world
                && strong_stamp(ctx, mass).await? == self.mass,
            "Rail or world changed during endpoint inspection"
        );
        for line in lines {
            println!("{line}");
        }
        Ok(())
    }

    async fn read_status(
        &mut self,
        ctx: &Ctx,
        controller: u64,
        actor: &StrongStamp,
        show_endpoint_names: bool,
    ) -> Result<Status> {
        let mass = self.mass.basic.address;
        let manager: u64 = ctx.read(mass + 0x38).await?;
        let address = actor.basic.address;
        let component = strong_stamp(ctx, ctx.read(address + 760).await?).await?;
        ensure!(
            path(ctx, component.basic.class).await?
                == "/Script/ChimeraMassCommon.CrMassActorComponent"
                && ctx.read::<u64>(component.basic.address + 32).await? == address,
            "Rail Mass component owner or class changed"
        );
        let handle: u64 = ctx.read(component.basic.address + 200).await?;
        self.entity_id(ctx, handle).await.context("Rail persistent entity identity")?;
        rail_debug!("Aimed logistics rail validated; tracing its source");
        let source = self.trace(ctx, manager, handle, show_endpoint_names).await;
        rail_debug!("Rail trace result: {source:?}");
        ensure!(
            self.target(ctx, controller).await?.as_ref() == Some(actor)
                && ctx.read::<u64>(address + 760).await? == component.basic.address
                && ctx.read::<u64>(component.basic.address + 200).await? == handle
                && strong_stamp(ctx, component.basic.address).await? == component
                && ctx.read::<u64>(mass + 0x38).await? == manager
                && ctx.read::<u64>(mass + 32).await? == self.world
                && strong_stamp(ctx, mass).await? == self.mass,
            "Target or world changed during the rail trace"
        );
        Ok(source)
    }

    async fn target(&mut self, ctx: &Ctx, controller: u64) -> Result<Option<StrongStamp>> {
        let [target, deconstructible] = self.target_offsets;
        let building: u64 = ctx.read(controller + target).await?;
        let address = if building != 0 {
            building
        } else {
            ctx.read(controller + deconstructible).await?
        };
        if address == 0 {
            return Ok(None);
        }
        let actor = strong_stamp(ctx, address).await.context("Aimed actor allocation")?;
        let class = actor.basic.class;
        let proof = strong_stamp(ctx, class).await?;
        let rail =
            if let Some((_, rail)) = self.classes.get(&class).filter(|(old, _)| *old == proof) {
                *rail
            } else {
                let rail = path(ctx, class).await?.starts_with(RAIL_PREFIX);
                if self.classes.len() >= 128 {
                    self.classes.clear();
                }
                self.classes.insert(class, (proof, rail));
                rail
            };
        Ok(rail.then_some(actor))
    }

    async fn trace(
        &mut self,
        ctx: &Ctx,
        manager: u64,
        rail: u64,
        show_endpoint_names: bool,
    ) -> Status {
        let complete = |walk: Result<Walk>| match walk {
            Ok(walk) if !walk.failed => Some(walk),
            Ok(_) => None,
            Err(error) => {
                rail_debug!("Rail direction withheld: {error:#}");
                let _ = error;
                None
            }
        };
        let destination = complete(self.walk(ctx, manager, rail, Direction::Downstream).await);
        let source = complete(self.walk(ctx, manager, rail, Direction::Upstream).await);
        let source_unresolved = source.is_none();
        let destination_unresolved = destination.is_none();
        let source = source.unwrap_or_default();
        let destination = destination.unwrap_or_default();
        if (source_unresolved || destination_unresolved)
            && source.sources.is_empty()
            && destination.sources.is_empty()
        {
            return Status::Error;
        }
        let mut source_endpoint = None;
        let mut destination_endpoints = Vec::new();
        let mut additional_destinations = 0;
        if show_endpoint_names {
            if let Some((&handle, &storage)) =
                source.endpoints.first_key_value().filter(|_| source.endpoints.len() == 1)
            {
                source_endpoint = self.building_endpoint(ctx, manager, handle, storage).await;
            }
            for (&handle, &storage) in destination.endpoints.iter().take(MAX_NAMED_DESTINATIONS) {
                if let Some(endpoint) = self.building_endpoint(ctx, manager, handle, storage).await
                {
                    destination_endpoints.push(endpoint);
                }
            }
            additional_destinations =
                destination.endpoints.len().saturating_sub(MAX_NAMED_DESTINATIONS);
        }
        Status::Trace(Trace {
            sources: source.sources.into_iter().collect(),
            destination_requirements: destination.sources.into_iter().collect(),
            unconfigured_source: source.unconfigured,
            source_unresolved: source_unresolved || source.selection_unresolved,
            destination_unresolved: destination_unresolved
                || destination.unconfigured
                || destination.selection_unresolved,
            source_endpoint,
            destination_endpoints,
            additional_destinations,
        })
    }

    async fn walk(
        &mut self,
        ctx: &Ctx,
        manager: u64,
        root: u64,
        direction: Direction,
    ) -> Result<Walk> {
        let mut walk = Walk::default();
        let mut seen = BTreeSet::new();
        let mut pending = VecDeque::from([(root, None)]);
        let deadline = Instant::now() + Duration::from_millis(50);
        while let Some((rail, expected_node)) = pending.pop_front() {
            if seen.len() >= MAX_RAILS || Instant::now() >= deadline {
                walk.failed = true;
                break;
            }
            if !seen.insert((rail, expected_node)) {
                continue;
            }
            let [upstream, downstream] = self.endpoints(ctx, manager, rail).await?;
            let (endpoint, previous) = match direction {
                Direction::Upstream => (upstream, downstream),
                Direction::Downstream => (downstream, upstream),
            };
            // Bidirectional ports may advertise a candidate rail that points the wrong way.
            if expected_node
                .is_some_and(|expected| previous.as_ref().map(|e| e.handle) != Some(expected))
            {
                continue;
            }
            let Some(Endpoint {
                handle: node,
                sockets,
            }) = endpoint
            else {
                continue;
            };
            let configured = self
                .node(ctx, manager, node, ReadKind::Source)
                .await
                .context("Rail endpoint configuration")?;
            rail_debug!(
                "Endpoint upstream={} pass_through={} building={} receiver={} dispatcher={} selection={:?}",
                matches!(direction, Direction::Upstream),
                configured.passes_through,
                configured.building,
                configured.cargo_receiver,
                configured.cargo_sender,
                configured.source
            );
            let cargo_sender = configured.cargo_sender && !configured.cargo_receiver;
            if cargo_sender
                || (configured.cargo_receiver && matches!(direction, Direction::Upstream))
            {
                walk.endpoints.insert(node, false);
                match self.cargo_items(ctx, manager, node, cargo_sender).await {
                    Ok(Some(source)) => {
                        walk.sources.insert(source);
                    }
                    Err(error) => {
                        rail_debug!("Cargo item withheld: {error:#}");
                        let _ = error;
                        walk.failed = true;
                    }
                    Ok(None) => walk.unconfigured = true,
                }
            } else if let Some(source) = configured.source {
                walk.endpoints.insert(node, matches!(source, Source::Filter(_)));
                walk.sources.insert(source);
            } else if configured.cargo_receiver
                || (configured.building && !configured.passes_through)
            {
                walk.endpoints.insert(node, false);
                if configured.selection_unresolved {
                    walk.selection_unresolved = true;
                } else {
                    walk.unconfigured = true;
                }
            } else {
                let next = connected_rails(&sockets, rail, direction)?;
                pending.extend(next.into_iter().map(|next| (next, Some(node))));
            }
        }
        Ok(walk)
    }

    async fn endpoints(
        &mut self,
        ctx: &Ctx,
        manager: u64,
        rail: u64,
    ) -> Result<[Option<Endpoint>; 2]> {
        let ends = self
            .node(ctx, manager, rail, ReadKind::Rail)
            .await?
            .ends
            .context("Rail connection data unavailable")?;
        let mut endpoints = [None, None];
        for (slot, (id, handle)) in endpoints.iter_mut().zip(ends) {
            if handle == 0 && (id == 0 || id == u32::MAX) {
                continue;
            }
            ensure!(handle != 0, "Rail endpoint identity unavailable");
            ensure!(self.entity_id(ctx, handle).await? == id, "Rail endpoint identity changed");
            let sockets = self.node(ctx, manager, handle, ReadKind::Sockets).await?.sockets;
            *slot = Some(Endpoint {
                handle,
                sockets,
            });
        }
        orient_endpoints(endpoints, rail)
    }

    async fn cargo_items(
        &self,
        ctx: &Ctx,
        manager: u64,
        building: u64,
        sender: bool,
    ) -> Result<Option<Source>> {
        use jmap_dumper::objects::{ZArrayProperty, ZStructProperty};
        let state_slot = self.world + self.state_offset;
        let state = strong_stamp(ctx, ctx.read(state_slot).await?).await?;
        let field =
            crate::codex::field(ctx, state.basic.class, "PackageTransportReplicator").await?;
        ensure!(field.element_size().read().await? == 8);
        let slot = state.basic.address + field.offset_internal().read().await? as u64;
        let replicator = strong_stamp(ctx, ctx.read(slot).await?).await?;
        let ty = replicator.basic.class;
        ensure!(path(ctx, ty).await? == "/Script/Chimera.CrPackageTransportReplicator");
        let address = replicator.basic.address;
        let subsystem = strong_stamp(ctx, ctx.read(address + 688).await?).await?;
        let sub = subsystem.basic.address;
        ensure!(
            path(ctx, subsystem.basic.class).await?
                == "/Script/Chimera.CrPackageTransportSubsystem"
                && ctx.read::<u64>(sub + 32).await? == self.world
                && ctx.read::<u64>(sub + 48).await? == state.basic.address
        );

        let connections = crate::codex::field(ctx, ty, "ConnectionsContainer").await?;
        ensure!(
            connections.offset_internal().read().await? == 1192
                && connections.element_size().read().await? == 288
        );
        let container_type = connections.cast::<ZStructProperty>().struct_().read().await?;
        let data = crate::codex::field(ctx, container_type.address(), "ConnectionsData").await?;
        ensure!(data.offset_internal().read().await? == 264);
        let row = data.cast::<ZArrayProperty>().inner().read().await?;
        let stride = row.element_size().read().await?;
        let row_type = row.cast::<ZStructProperty>().struct_().read().await?;
        ensure!(
            path(ctx, row_type.address()).await?
                == "/Script/Chimera.CrPackageTransportConnectionData"
        );

        let registry = self.persistent.basic.address;
        let id = self.entity_id(ctx, building).await?;
        let rows = match stride {
            112 => array::<112>(ctx, address + 1456, 512)
                .await?
                .1
                .iter()
                .map(CargoLink::decode)
                .collect::<Vec<_>>(),
            120 => array::<120>(ctx, address + 1456, 512)
                .await?
                .1
                .iter()
                .map(CargoLink::decode)
                .collect(),
            _ => anyhow::bail!("Cargo connection row size"),
        };
        let sender_receivers = crate::codex::field(ctx, ty, "SenderReceiversContainer").await?;
        ensure!(
            sender_receivers.offset_internal().read().await? == 904
                && sender_receivers.element_size().read().await? == 288
        );
        let endpoint_container =
            sender_receivers.cast::<ZStructProperty>().struct_().read().await?;
        let endpoint_field =
            crate::codex::field(ctx, endpoint_container.address(), "AllSenderReceiversData")
                .await?;
        ensure!(
            endpoint_field.offset_internal().read().await? == 264
                && endpoint_field
                    .cast::<ZArrayProperty>()
                    .inner()
                    .read()
                    .await?
                    .element_size()
                    .read()
                    .await?
                    == 80
        );
        let (_, endpoints) = array::<80>(ctx, address + 1168, 1024).await?;
        let endpoint = |id: u32, sender: bool| {
            endpoints.iter().find(|row| u32_at(*row, 24) == id && (row[12] != 0) == sender)
        };
        let registered = endpoint(id, sender).is_some();
        let mut items = BTreeSet::new();
        // Cargo records retain selections even when there is no active shipment.
        for row in
            rows.into_iter().filter(|row| registered && row.building(sender) == id && row.item != 0)
        {
            let other = row.building(!sender);
            if endpoint(other, !sender).is_none() {
                continue;
            }
            let entry = lookup::<32>(ctx, registry + 48, &other.to_le_bytes(), other).await?;
            let other_handle = u64_at(&entry, 16);
            ensure!(other_handle != building && self.entity_id(ctx, other_handle).await? == other);
            EntityRow::read(ctx, manager, other_handle).await?;
            items.insert(asset(ctx, row.item).await?);
            ensure!(items.len() <= MAX_ITEMS);
        }
        ensure!(
            ctx.read::<u64>(address + 1472).await? == address
                && ctx.read::<u64>(address + 1184).await? == address
                && ctx.read::<u64>(address + 688).await? == sub
                && ctx.read::<u64>(state_slot).await? == state.basic.address
                && ctx.read::<u64>(slot).await? == address
                && strong_stamp(ctx, address).await? == replicator
                && strong_stamp(ctx, sub).await? == subsystem
                && strong_stamp(ctx, registry).await? == self.persistent
        );
        Ok((!items.is_empty()).then(|| Source::Cargo(items.into_iter().collect())))
    }

    async fn building_endpoint(
        &self,
        ctx: &Ctx,
        manager: u64,
        handle: u64,
        storage: bool,
    ) -> Option<BuildingEndpoint> {
        let row = EntityRow::read(ctx, manager, handle).await.ok()?;
        let placement = row.building_placement(ctx).await.ok().flatten();
        let custom_name = if let Some(names) = self.building_names.as_ref() {
            self.read_building_name(ctx, manager, names, handle).await.ok().flatten()
        } else {
            None
        };
        (EntityRow::read(ctx, manager, handle).await.ok()? == row).then_some(BuildingEndpoint {
            placement,
            custom_name,
            storage,
        })
    }

    async fn read_building_name(
        &self,
        ctx: &Ctx,
        manager: u64,
        names: &StrongStamp,
        handle: u64,
    ) -> Result<Option<String>> {
        let address = names.basic.address;
        ensure!(
            strong_stamp(ctx, address).await? == *names
                && ctx.read::<u64>(address + 32).await? == self.world
                && strong_stamp(ctx, self.persistent.basic.address).await? == self.persistent,
            "Rail building name binding changed"
        );
        let row = EntityRow::read(ctx, manager, handle).await?;
        let id = self.entity_id(ctx, handle).await?;
        let key = id.to_le_bytes();
        // This exact-build map stores a persistent entity ID and a bounded UTF-16 FString.
        let map = address + 80;
        let entry = lookup::<40>(ctx, map, &key, id).await?;
        let length = u32_at(&entry, 24);
        let capacity = u32_at(&entry, 28);
        ensure!((1..=256).contains(&length) && (length..=4096).contains(&capacity));
        let text = pointer(u64_at(&entry, 16))?;
        let mut before = [0; 512];
        let mut after = [0; 512];
        let byte_count = length as usize * 2;
        ctx.read_buf(text, &mut before[..byte_count]).await?;
        ctx.read_buf(text, &mut after[..byte_count]).await?;
        ensure!(
            before[..byte_count] == after[..byte_count]
                && lookup::<40>(ctx, map, &key, id).await? == entry
                && self.entity_id(ctx, handle).await? == id
                && EntityRow::read(ctx, manager, handle).await? == row
                && strong_stamp(ctx, address).await? == *names
                && strong_stamp(ctx, self.persistent.basic.address).await? == self.persistent,
            "Rail building name or identity changed"
        );
        let words = before[..byte_count].as_chunks::<2>().0;
        let Some(([0, 0], words)) = words.split_last() else {
            anyhow::bail!("Rail building name terminator missing");
        };
        let name: String = char::decode_utf16(words.iter().copied().map(u16::from_le_bytes))
            .collect::<std::result::Result<_, _>>()?;
        let name = name.trim();
        Ok((!name.is_empty() && !name.chars().any(char::is_control)).then(|| name.to_owned()))
    }

    async fn entity_id(&self, ctx: &Ctx, handle: u64) -> Result<u32> {
        let registry = self.persistent.basic.address;
        let reverse =
            lookup::<32>(ctx, registry + 128, &handle.to_le_bytes(), handle_hash(handle)).await?;
        let id = u32_at(&reverse, 8);
        ensure!(id != 0 && id != u32::MAX);
        let forward = lookup::<32>(ctx, registry + 48, &id.to_le_bytes(), id).await?;
        ensure!(u64_at(&forward, 16) == handle);
        Ok(id)
    }

    async fn node(&mut self, ctx: &Ctx, manager: u64, handle: u64, kind: ReadKind) -> Result<Node> {
        let row = EntityRow::read(ctx, manager, handle).await?;
        if !self.columns.contains_key(&row.arch) {
            let columns = row.bind_columns(ctx).await?;
            if self.columns.len() >= 128 {
                self.columns.clear();
            }
            self.columns.insert(row.arch, columns);
        }
        let mut node = Node::default();
        let mut inventory = None;
        for column in &self.columns[&row.arch] {
            let layout = bytes::<16>(ctx, row.columns + u64::from(column.index) * 16).await?;
            ensure!(column.index < u32_at(&row.configs, 8) && u64_at(&layout, 0) == column.ty);
            let offset = u32_at(&layout, 8);
            ensure!(offset <= 16 * 1024 * 1024);
            let at =
                row.data + u64::from(offset) + u64::from(row.linear % row.capacity) * column.stride;
            match (column.kind, kind) {
                (ColumnKind::Spline, ReadKind::Rail) => {
                    let refs = stable::<32>(ctx, at + 80).await?;
                    node.ends = Some([
                        (u32_at(&refs, 0), u64_at(&refs, 8)),
                        (u32_at(&refs, 16), u64_at(&refs, 24)),
                    ]);
                }
                (ColumnKind::Sockets, ReadKind::Sockets) => {
                    node.sockets =
                        array::<80>(ctx, at, 32).await?.1.into_iter().map(Socket::decode).collect();
                }
                (ColumnKind::Craft, ReadKind::Source) => {
                    node.building = true;
                    let selected: u64 = ctx.read(at).await?;
                    if selected != 0 {
                        let recipe = asset_reference(ctx, selected)
                            .await
                            .context("Selected factory recipe")?;
                        node.selection_unresolved = recipe.is_none();
                        node.source = recipe.map(Source::Recipe);
                    }
                    ensure!(ctx.read::<u64>(at).await? == selected, "Recipe changed");
                }
                (ColumnKind::Inventory, ReadKind::Source) => inventory = Some(at + 552),
                (ColumnKind::CargoReceiver, ReadKind::Source) => node.cargo_receiver = true,
                (ColumnKind::CargoEndpoint, ReadKind::Source) => node.cargo_sender = true,
                _ => {}
            }
            ensure!(bytes::<16>(ctx, row.columns + u64::from(column.index) * 16).await? == layout);
        }
        // An archetype can expose crafting and inventory fragments. Use a selected recipe
        // first, then check for an explicit filter before classifying the endpoint as unset.
        if matches!(kind, ReadKind::Source)
            && node.source.is_none()
            && !node.selection_unresolved
            && !node.cargo_receiver
            && !node.cargo_sender
        {
            if let Some(at) = inventory {
                let (available, filters) = filters(ctx, at).await?;
                node.building |= available;
                if !filters.is_empty() {
                    node.source = Some(Source::Filter(filters));
                }
            }
            if node.source.is_none()
                && let Some(passes_through) = row.building_routes_rails(ctx).await?
            {
                node.building = true;
                node.passes_through = passes_through;
            }
        }
        ensure!(EntityRow::read(ctx, manager, handle).await? == row, "Rail entity moved");
        Ok(node)
    }
}

struct Endpoint {
    handle: u64,
    sockets: Vec<Socket>,
}

fn orient_endpoints(
    mut endpoints: [Option<Endpoint>; 2],
    rail: u64,
) -> Result<[Option<Endpoint>; 2]> {
    if let [Some(start), Some(end)] = &endpoints {
        ensure!(start.handle != end.handle, "Rail endpoints share an identity");
    }
    let [start, end] = endpoints
        .each_ref()
        .map(|endpoint| endpoint.as_ref().map(|e| socket_role(&e.sockets, rail)));
    ensure!(start != Some(0) && end != Some(0), "Rail endpoint sockets disagree");
    let forward =
        start.is_none_or(|role| role & OUTPUT != 0) && end.is_none_or(|role| role & INPUT != 0);
    let reverse =
        start.is_none_or(|role| role & INPUT != 0) && end.is_none_or(|role| role & OUTPUT != 0);
    // A bidirectional port preserves the authored spline direction when both orders agree.
    ensure!(forward || reverse, "Rail endpoint sockets disagree");
    if !forward {
        endpoints.swap(0, 1);
    }
    Ok(endpoints)
}

fn routes_rails(placement: &str) -> bool {
    placement
        .strip_prefix("/Game/Chimera/Buildings/DroneConnections/")
        .is_some_and(|path| path.starts_with("DroneJunction/") || path.starts_with("DronePole/"))
}

fn socket_role(sockets: &[Socket], rail: u64) -> u8 {
    let mut ports = sockets.iter().filter(|socket| socket.rail == rail);
    let Some(port) = ports.next() else {
        return 0;
    };
    if port.role <= INPUT | OUTPUT && ports.all(|other| other.role == port.role) {
        port.role
    } else {
        0
    }
}

fn connected_rails(sockets: &[Socket], rail: u64, direction: Direction) -> Result<BTreeSet<u64>> {
    let (arrive, depart) = direction.ports();
    let mut current =
        sockets.iter().filter(|socket| socket.rail == rail && socket.role & arrive != 0);
    let port = current.next().context("Rail junction input unavailable")?;
    ensure!(current.all(|socket| socket.lane == port.lane), "Rail junction lane is ambiguous");
    let connections: BTreeSet<_> = sockets
        .iter()
        .filter(|socket| {
            socket.role & depart != 0
                && socket.rail != 0
                && socket.rail != rail
                && socket.lane == port.lane
        })
        .map(|socket| socket.rail)
        .collect();
    ensure!(
        port.lane.is_none() || connections.len() <= 1,
        "Rail junction lane has multiple connections"
    );
    Ok(connections)
}

#[derive(PartialEq, Eq)]
struct EntityRow {
    arch: u64,
    linear: u32,
    capacity: u32,
    descriptor: u64,
    data: u64,
    columns: u64,
    configs: [u8; 16],
    entity: [u8; 24],
    pages: [u8; 24],
    chunks: [u8; 16],
}

impl EntityRow {
    async fn read(ctx: &Ctx, manager: u64, handle: u64) -> Result<Self> {
        let index = handle as u32;
        let serial = (handle >> 32) as u32;
        let pages = bytes::<24>(ctx, pointer(manager)? + 0x30).await?;
        let page_size = u32_at(&pages, 0);
        ensure!(
            page_size.is_power_of_two()
                && page_size <= 1_048_576
                && index != 0
                && serial != 0
                && index / page_size < u32_at(&pages, 4)
                && u32_at(&pages, 4) <= 4096
        );
        let table = pointer(u64_at(&pages, 16))?;
        let slot = table + u64::from(index / page_size) * 8;
        let page: u64 = ctx.read(slot).await?;
        let entity = bytes::<24>(ctx, pointer(page)? + u64::from(index % page_size) * 24).await?;
        ensure!(u32_at(&entity, 16) & 0x3fffffff == serial);
        let arch = pointer(u64_at(&entity, 0))?;
        let entry = lookup::<16>(ctx, arch + 0x1d0, &index.to_le_bytes(), index).await?;
        let linear = u32_at(&entry, 4);
        let chunks = bytes::<16>(ctx, arch + 0x1c0).await?;
        let capacity: u32 = ctx.read(arch + 0x2a8).await?;
        ensure!((1..=1_048_576).contains(&capacity) && linear / capacity < u32_at(&chunks, 8));
        let descriptor = pointer(u64_at(&chunks, 0))? + u64::from(linear / capacity) * 144;
        let data = pointer(ctx.read(descriptor).await?)?;
        ensure!(
            ctx.read::<u64>(data + u64::from(linear % capacity) * 8).await? == handle,
            "Mass chunk entity identity changed"
        );
        let configs = bytes::<16>(ctx, arch + 0x1b0).await?;
        let columns = match u64_at(&configs, 0) {
            0 => arch + 0xb0,
            heap => pointer(heap)?,
        };
        ensure!(u32_at(&configs, 8) <= 512);
        Ok(Self {
            arch,
            linear,
            capacity,
            descriptor,
            data,
            columns,
            configs,
            entity,
            pages,
            chunks,
        })
    }

    async fn building_routes_rails(&self, ctx: &Ctx) -> Result<Option<bool>> {
        Ok(self.building_placement(ctx).await?.as_deref().map(routes_rails))
    }

    async fn building_placement(&self, ctx: &Ctx) -> Result<Option<String>> {
        for value in array::<16>(ctx, self.descriptor + 112, 64).await?.1 {
            let holder = pointer(u64_at(&value, 0))?;
            let ty = pointer(ctx.read::<u64>(holder).await?)?;
            if path(ctx, ty).await? != "/Script/Chimera.CrBuildingParameters" {
                continue;
            }
            let alignment: u16 = ctx.read(ty + 0x5c).await?;
            ensure!(
                ctx.read::<u32>(ty + 0x58).await? == 24
                    && alignment.is_power_of_two()
                    && alignment <= 256
            );
            let slot = (holder + 8).next_multiple_of(u64::from(alignment));
            let placement: u64 = ctx.read(slot).await?;
            if placement == 0 {
                return Ok(None);
            }
            let id = asset(ctx, placement).await?;
            ensure!(ctx.read::<u64>(slot).await? == placement);
            return Ok(Some(id));
        }
        Ok(None)
    }

    async fn bind_columns(&self, ctx: &Ctx) -> Result<Vec<Column>> {
        let mut results = Vec::new();
        for index in 0..u32_at(&self.configs, 8) {
            let ty: u64 = ctx.read(self.columns + u64::from(index) * 16).await?;
            let proof = strong_stamp(ctx, ty).await?;
            let (kind, minimum) = match path(ctx, ty).await?.as_str() {
                "/Script/AuActorPlacement.AuSplineConnectionFragment" => (ColumnKind::Spline, 112),
                "/Script/Chimera.CrLogisticsSocketsFragment" => (ColumnKind::Sockets, 16),
                "/Script/Chimera.CrCraftingFragment" => (ColumnKind::Craft, 16),
                "/Script/Chimera.CrInventoryFragment" => (ColumnKind::Inventory, 568),
                "/Script/Chimera.CrPackageReceiverFragment" => (ColumnKind::CargoReceiver, 49),
                "/Script/Chimera.CrPackageSenderReceiverFragment" => (ColumnKind::CargoEndpoint, 1),
                _ => continue,
            };
            let size: u32 = ctx.read(ty + 0x58).await?;
            let align: u16 = ctx.read(ty + 0x5c).await?;
            ensure!(
                (minimum..=4096).contains(&size)
                    && align.is_power_of_two()
                    && align <= 256
                    && strong_stamp(ctx, ty).await? == proof
            );
            results.push(Column {
                index,
                ty,
                kind,
                stride: u64::from(size).next_multiple_of(u64::from(align)),
            });
        }
        Ok(results)
    }
}

// Native persistent entity reverse-map hash.
fn handle_hash(handle: u64) -> u32 {
    let mut a = (handle as u32).wrapping_sub((handle >> 32) as u32);
    let mut b = (handle >> 32) as u32;
    let mut c = 0x9e3779b9u32;
    a ^= b >> 13;
    c = c.wrapping_sub(a).wrapping_sub(b);
    c ^= a << 8;
    b = b.wrapping_sub(c).wrapping_sub(a);
    b ^= c >> 13;
    a = a.wrapping_sub(c).wrapping_sub(b);
    a ^= b >> 12;
    c = c.wrapping_sub(a).wrapping_sub(b);
    c ^= a << 16;
    b = b.wrapping_sub(c).wrapping_sub(a);
    b ^= c >> 5;
    a = a.wrapping_sub(c).wrapping_sub(b);
    a ^= b >> 3;
    c = c.wrapping_sub(a).wrapping_sub(b);
    c ^= a << 10;
    b = b.wrapping_sub(c).wrapping_sub(a);
    b ^= c >> 15;
    b
}

struct CargoLink {
    sender: u32,
    receiver: u32,
    item: u64,
}

impl CargoLink {
    fn building(&self, sender: bool) -> u32 {
        if sender {
            self.sender
        } else {
            self.receiver
        }
    }

    fn decode<const N: usize>(row: &[u8; N]) -> Self {
        Self {
            sender: u32_at(row, 24),
            receiver: u32_at(row, 48),
            item: u64_at(row, 88),
        }
    }
}

async fn filters(ctx: &Ctx, at: u64) -> Result<(bool, Vec<String>)> {
    let (header, rows) = array::<104>(ctx, at, 32).await?;
    let mut items = BTreeSet::new();
    for (index, row) in rows.iter().enumerate() {
        if row[96] != 0 {
            continue;
        }
        let slot = u64_at(&header, 0) + (index * 104) as u64;
        let (before, refs) = array::<8>(ctx, slot + 80, 16).await?;
        ensure!(before == row[80..96] && ctx.read::<u8>(slot + 96).await? == row[96]);
        for reference in refs {
            let item = u64_at(&reference, 0);
            if item != 0 {
                items.insert(asset(ctx, item).await.context("Storage filter item")?);
            }
            ensure!(items.len() <= MAX_ITEMS);
        }
    }
    ensure!(bytes::<16>(ctx, at).await? == header);
    Ok((!rows.is_empty(), items.into_iter().collect()))
}

async fn asset(ctx: &Ctx, at: u64) -> Result<String> {
    asset_reference(ctx, at).await?.context("Rail reference is not an authored asset")
}

async fn asset_reference(ctx: &Ctx, at: u64) -> Result<Option<String>> {
    // Prove the selected object is stable before classifying it as a runtime-only reference.
    let proof = crate::codex::stamp(ctx, at).await?;
    let name = proof["path"].as_str().context("Rail asset path")?;
    let id = name.split_once('.').map_or(name, |(id, _)| id);
    ensure!(crate::codex::stamp(ctx, at).await? == proof, "Rail asset changed");
    Ok(asset_id(id).then(|| id.to_owned()))
}

async fn array<const N: usize>(ctx: &Ctx, at: u64, limit: u32) -> Result<([u8; 16], Vec<[u8; N]>)> {
    let header = bytes::<16>(ctx, at).await?;
    let count = u32_at(&header, 8);
    ensure!(count <= limit && (count..=1024).contains(&u32_at(&header, 12)));
    let mut raw = vec![0; count as usize * N];
    if count > 0 {
        let data = pointer(u64_at(&header, 0))?;
        ctx.read_buf(data, &mut raw).await?;
        let mut verify = vec![0; raw.len()];
        ctx.read_buf(data, &mut verify).await?;
        ensure!(verify == raw, "Rail array changed");
    }
    ensure!(bytes::<16>(ctx, at).await? == header);
    Ok((header, raw.as_chunks::<N>().0.to_vec()))
}

fn pointer(address: u64) -> Result<u64> {
    ensure!((0x10000..0x800000000000).contains(&address) && address.is_multiple_of(8));
    Ok(address)
}
fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}
fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}
async fn bytes<const N: usize>(ctx: &Ctx, at: u64) -> Result<[u8; N]> {
    let mut data = [0; N];
    ctx.read_buf(at, &mut data).await?;
    Ok(data)
}
async fn stable<const N: usize>(ctx: &Ctx, at: u64) -> Result<[u8; N]> {
    let before = bytes(ctx, at).await?;
    ensure!(bytes::<N>(ctx, at).await? == before);
    Ok(before)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn socket(rail: u64, role: u8, lane: Option<u32>) -> Socket {
        Socket {
            rail,
            role,
            lane,
        }
    }

    #[test]
    fn a_single_endpoint_stays_on_the_correct_side_of_the_rail() {
        let port = |role| {
            Some(Endpoint {
                handle: 1,
                sockets: vec![socket(10, role, None)],
            })
        };
        let side = |endpoints: [Option<Endpoint>; 2]| {
            orient_endpoints(endpoints, 10).unwrap().map(|endpoint| endpoint.map(|e| e.handle))
        };
        assert_eq!(side([None, port(INPUT)]), [None, Some(1)]);
        assert_eq!(side([port(INPUT), None]), [None, Some(1)]);
        assert_eq!(side([None, port(OUTPUT)]), [Some(1), None]);
        assert_eq!(side([None, port(INPUT | OUTPUT)]), [None, Some(1)]);
        assert_eq!(side([None, None]), [None, None]);
        assert!(orient_endpoints([port(0), None], 10).is_err());
    }

    #[test]
    fn a_rail_support_routes_both_directions_without_an_item_filter() {
        assert!(routes_rails(
            "/Game/Chimera/Buildings/DroneConnections/DronePole/PoleVariants/600/BD_DronePole_600"
        ));
        assert!(routes_rails(
            "/Game/Chimera/Buildings/DroneConnections/DroneJunction/DroneLane_3/BD_DroneLane_3_600"
        ));
        assert!(!routes_rails(
            "/Game/Chimera/Buildings/PackageStation/PackageSender/DA_PackageSender"
        ));
        let sockets = [socket(10, INPUT, None), socket(20, OUTPUT, None)];
        assert_eq!(connected_rails(&sockets, 10, Direction::Downstream).unwrap(), [20].into());
        assert_eq!(connected_rails(&sockets, 20, Direction::Upstream).unwrap(), [10].into());
    }

    #[test]
    fn downstream_rail_follows_its_own_multirail_lane() {
        let mut sockets = [
            socket(10, INPUT, Some(1)),
            socket(11, OUTPUT, Some(1)),
            socket(20, INPUT, Some(2)),
            socket(21, OUTPUT, Some(2)),
            socket(30, INPUT, Some(3)),
            socket(31, OUTPUT, Some(3)),
        ];
        assert_eq!(connected_rails(&sockets, 21, Direction::Upstream).unwrap(), [20].into());
        assert_eq!(connected_rails(&sockets, 20, Direction::Downstream).unwrap(), [21].into());
        sockets[2].rail = 0;
        assert!(connected_rails(&sockets, 21, Direction::Upstream).unwrap().is_empty());
        sockets[0].lane = Some(2);
        sockets[2].rail = 20;
        assert!(connected_rails(&sockets, 21, Direction::Upstream).is_err());
    }

    #[test]
    fn a_shared_junction_walks_all_connected_branches_in_the_requested_direction() {
        let sockets = [
            socket(10, INPUT, None),
            socket(20, INPUT, None),
            socket(31, OUTPUT, None),
            socket(32, INPUT | OUTPUT, None),
            socket(0, INPUT | OUTPUT, None),
        ];
        assert_eq!(
            connected_rails(&sockets, 31, Direction::Upstream).unwrap(),
            [10, 20, 32].into()
        );
        assert_eq!(connected_rails(&sockets, 10, Direction::Downstream).unwrap(), [31, 32].into());
    }
}
