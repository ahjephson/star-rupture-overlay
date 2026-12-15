//! Update 3 map markers and connected zipline endpoints, sampled on the reader worker.
use super::{Resident, StrongStamp, strong_stamp};
use crate::path;
use anyhow::{Context, Result, ensure};
use jmap_dumper::{
    containers::FName,
    mem::{Ctx, Ptr},
};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

#[path = "core_positions.rs"]
pub(super) mod core_positions;
#[path = "zipline_network.rs"]
mod zipline_network;
pub(super) use core_positions::HabitatCandidates;

pub(in crate::live_context) const BUILD: &str =
    "8ecafcc75568571a62bd0d9aa51a3b10c89141f21bd75c5a3d59f2f3003f9e47";
pub(in crate::live_context) fn supports_loading_screen(hash: &str) -> bool {
    matches!(hash, BUILD | crate::HOTFIX_041_HASH)
}

const LIMIT: usize = 4096;
// Include the largest zoomed-out view and room to travel before the next landmark sample.
const ZIPLINE_MAP_RANGE: f64 = 150_000.;

#[derive(Clone, Copy)]
pub(super) struct ZiplineTrack {
    pub actor: u64,
    pub ends: [[f64; 3]; 2],
}

#[derive(Clone, Default)]
pub(super) struct Cache {
    refreshed: Option<Instant>,
    buildings: [Vec<[f64; 2]>; 3],
    building_sampled_at: [Option<Instant>; 3],
    endpoints: Vec<[f64; 2]>,
    pub(super) tracks: Arc<[ZiplineTrack]>,
    pub(super) zipline_components: Arc<HashMap<u64, usize>>,
    endpoints_sampled_at: Option<Instant>,
}

const ZIPLINE_SWITCH_MARGIN: f64 = 1200.; // 12 metres in game units.
const ZIPLINE_SWITCH_RATIO: f64 = 0.85;

impl Cache {
    fn update_buildings(
        &mut self,
        now: Instant,
        live: [Option<Vec<[f64; 2]>>; 3],
        replicated: [Vec<[f64; 2]>; 3],
    ) {
        for (i, (live, replicated)) in live.into_iter().zip(replicated).enumerate() {
            if let Some(points) = live {
                self.buildings[i] = points;
                self.building_sampled_at[i] = Some(now);
            } else if self.building_sampled_at[i]
                .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(3))
            {
                self.buildings[i] = replicated;
                self.building_sampled_at[i] = None;
            }
        }
    }

    pub(super) fn nearest(
        &self,
        position: [f64; 2],
        riding: bool,
        locked_zipline: &mut Option<[f64; 2]>,
    ) -> [Option<[f64; 2]>; 4] {
        let [habitat, core, teleporter] =
            self.buildings.each_ref().map(|points| nearest(points, position));
        let zipline = if riding {
            Some(position)
        } else {
            *locked_zipline = select_endpoint(&self.endpoints, *locked_zipline, position);
            *locked_zipline
        };
        [habitat, core, zipline, teleporter]
    }
}

pub(super) fn nearby_zipline_segments(
    tracks: &[ZiplineTrack],
    player: [f64; 2],
) -> (Arc<[starrupture_observation_model::compass::ZiplineSegment]>, Vec<u64>) {
    use starrupture_observation_model::compass::MAX_ZIPLINE_MAP_SEGMENTS;

    let mut segments: Vec<_> = tracks
        .iter()
        .filter_map(|track| {
            let [a, b] = track.ends.map(|[x, y, _]| [x, y]);
            let direction = [b[0] - a[0], b[1] - a[1]];
            let length_squared = distance_squared(a, b);
            if length_squared == 0. {
                return None;
            }
            let dot = (player[0] - a[0]) * direction[0] + (player[1] - a[1]) * direction[1];
            let t = (dot / length_squared).clamp(0., 1.);
            let closest = std::array::from_fn(|axis| a[axis] + t * direction[axis]);
            let distance = distance_squared(player, closest);
            (distance <= ZIPLINE_MAP_RANGE.powi(2)).then_some((distance, track.actor, [a, b]))
        })
        .collect();
    if segments.len() > MAX_ZIPLINE_MAP_SEGMENTS {
        segments.select_nth_unstable_by(MAX_ZIPLINE_MAP_SEGMENTS, |a, b| {
            a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1))
        });
        segments.truncate(MAX_ZIPLINE_MAP_SEGMENTS);
    }
    // Stable order lets the compositor reuse a frame when the same routes are still in view.
    segments.sort_unstable_by_key(|segment| segment.1);
    let actors = segments.iter().map(|segment| segment.1).collect();
    let lines = segments
        .into_iter()
        .map(|(_, _, ends)| ends.map(|point| point.map(|axis| axis as f32)))
        .collect();
    (lines, actors)
}

fn distance_squared(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
}

fn nearest(points: &[[f64; 2]], position: [f64; 2]) -> Option<[f64; 2]> {
    points
        .iter()
        .copied()
        .min_by(|&a, &b| distance_squared(a, position).total_cmp(&distance_squared(b, position)))
}

fn select_endpoint(
    points: &[[f64; 2]],
    previous: Option<[f64; 2]>,
    player: [f64; 2],
) -> Option<[f64; 2]> {
    let candidate = nearest(points, player)?;
    let Some(previous) = previous.filter(|p| points.contains(p)) else {
        return Some(candidate);
    };
    if previous == candidate {
        return Some(previous);
    }
    let current_distance = distance_squared(previous, player).sqrt();
    let candidate_distance = distance_squared(candidate, player).sqrt();
    if candidate_distance + ZIPLINE_SWITCH_MARGIN <= current_distance
        && candidate_distance <= current_distance * ZIPLINE_SWITCH_RATIO
    {
        Some(candidate)
    } else {
        Some(previous)
    }
}

impl Resident {
    async fn refresh_landmark_unlocks(&mut self) {
        if self.landmark_unlocks.is_none() {
            self.landmark_unlocks =
                crate::codex::LandmarkUnlocks::bind(&self.ctx, self.state).await.ok();
        }
        if let Some(reader) = &mut self.landmark_unlocks {
            if let Ok(unlocked) = reader.read(&self.ctx).await {
                self.landmark_unlocked = (unlocked, Some(Instant::now()));
                return;
            }
            self.landmark_unlocks = None;
        }
        if self.landmark_unlocked.1.is_some_and(|time| time.elapsed() >= Duration::from_secs(3)) {
            self.landmark_unlocked = Default::default();
        }
    }

    pub(super) async fn refresh_landmarks(&mut self) {
        if self.landmarks.refreshed.is_some_and(|time| time.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.refresh_landmark_unlocks().await;
        let mut cores = self.live_core_positions().await;
        if cores.is_err() {
            // Replication and the Mass index can change between guarded reads.
            // Retry once within the same worker deadline before using map data.
            cores = self.live_core_positions().await;
        }
        let mut habitat_candidates = self.habitat_candidates.take();
        let habitats = self.live_habitat_positions(&mut habitat_candidates).await.ok();
        if habitats.is_some() {
            self.habitat_candidates = habitat_candidates;
        }
        let teleporters = self.teleporter_positions().await;
        let replicated = if habitats.is_none() || cores.is_err() || teleporters.is_err() {
            self.map_buildings().await.unwrap_or_default()
        } else {
            Default::default()
        };
        self.landmarks.update_buildings(
            Instant::now(),
            [habitats, cores.ok(), teleporters.ok()],
            replicated,
        );
        let mut tracks = self.zipline_tracks().await;
        if tracks.is_err() && self.landmarks.endpoints_sampled_at.is_none() {
            tracks = self.zipline_tracks().await;
        }
        let now = Instant::now();
        if let Ok(tracks) = tracks {
            self.landmarks.endpoints = endpoint_positions(&tracks);
            if !self
                .landmarks
                .tracks
                .iter()
                .zip(&tracks)
                .all(|(a, b)| a.actor == b.actor && a.ends == b.ends)
                || self.landmarks.tracks.len() != tracks.len()
            {
                self.landmarks.zipline_components = Arc::new(zipline_network::components(&tracks));
                self.landmarks.tracks = tracks.into();
            }
            self.landmarks.endpoints_sampled_at = Some(now);
        } else if self
            .landmarks
            .endpoints_sampled_at
            .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(3))
        {
            self.landmarks.endpoints.clear();
            self.landmarks.tracks = Default::default();
            self.landmarks.zipline_components = Default::default();
            self.landmarks.endpoints_sampled_at = None;
        }
        self.landmarks.refreshed = Some(now);
    }

    pub(super) async fn map_replication_helper(&self) -> Result<(u64, StrongStamp)> {
        let ctx = &self.ctx;
        let slot = self.state
            + self.record.offset("Chimera.CrGameStateBase", "MapMenuDataReplicationHelper")?;
        let map: u64 = ctx.read(slot).await?;
        let allocation = strong_stamp(ctx, map).await?;
        ensure!(
            path(ctx, allocation.basic.class).await?
                == "/Script/Chimera.CrMapMenuDataReplicationHelper",
            "Map replicator type"
        );
        Ok((slot, allocation))
    }

    pub(super) async fn map_buildings(&self) -> Result<[Vec<[f64; 2]>; 3]> {
        let ctx = &self.ctx;
        let (slot, allocation) = self.map_replication_helper().await?;
        let map = allocation.basic.address;
        let container = map
            + self
                .record
                .offset("Chimera.CrMapMenuDataReplicationHelper", "BuildingsMarkerDataContainer")?;
        let header = bytes::<24>(ctx, container + 264).await?;
        ensure!(u64_at(&header, 16) == map);
        let revision: i32 = ctx.read(container + 84).await?;
        let count = count_at(&header, 8)?;
        let mut rows = vec![0; count * 64];
        if !rows.is_empty() {
            ctx.read_buf(u64_at(&header, 0), &mut rows).await?;
        }
        let mut names = HashMap::new();
        let mut buildings = [Vec::new(), Vec::new(), Vec::new()];
        for (index, row) in
            rows.as_chunks::<64>().0.iter().enumerate().filter(|(_, row)| matches!(row[56], 1 | 8))
        {
            let key = u64_at(row, 48);
            let kind = match names.entry(key) {
                std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let address = u64_at(&header, 0) + (index * 64 + 48) as u64;
                    let name = Ptr::<FName>::new(address, ctx.clone())?.read().await?;
                    *entry.insert(match name.as_str() {
                        "Habitat" | "HabitatBig" => Some(0),
                        "BaseCore" => Some(1),
                        "Teleporter" => Some(2),
                        _ => None,
                    })
                }
            };
            let point = [24, 28].map(|offset| f64::from(f32::from_bits(u32_at(row, offset))));
            if let Some(kind) = kind
                && valid(point)
            {
                buildings[kind].push(point);
            }
        }
        stable_payload(ctx, u64_at(&header, 0), &rows).await?;
        ensure!(
            bytes::<24>(ctx, container + 264).await? == header
                && ctx.read::<i32>(container + 84).await? == revision
                && ctx.read::<u64>(slot).await? == map
                && strong_stamp(ctx, map).await? == allocation
        );
        Ok(buildings)
    }

    pub(super) async fn teleporter_positions(&self) -> Result<Vec<[f64; 2]>> {
        let ctx = &self.ctx;
        let slot =
            self.state + self.record.offset("Chimera.CrGameStateBase", "TeleportReplicator")?;
        let replicator: u64 = ctx.read(slot).await?;
        let allocation = strong_stamp(ctx, replicator).await?;
        ensure!(
            path(ctx, allocation.basic.class).await? == "/Script/Chimera.CrTeleportReplicator",
            "Teleporter replicator type"
        );
        let container = replicator
            + self.record.offset("Chimera.CrTeleportReplicator", "TeleportersContainer")?;
        let header = bytes::<24>(ctx, container + 264).await?;
        ensure!(u64_at(&header, 16) == replicator, "Teleporter container owner");
        let revision: i32 = ctx.read(container + 84).await?;
        let count = count_at(&header, 8)?;
        let pointer = u64_at(&header, 0);
        let mut rows = vec![0; count * 64];
        if !rows.is_empty() {
            ctx.read_buf(pointer, &mut rows).await?;
        }
        let mut positions = Vec::with_capacity(count);
        for row in rows.as_chunks::<64>().0 {
            let point = [16, 24].map(|offset| f64::from_bits(u64_at(row, offset)));
            ensure!(valid(point), "Invalid teleporter position");
            positions.push(point);
        }
        stable_payload(ctx, pointer, &rows).await?;
        ensure!(
            bytes::<24>(ctx, container + 264).await? == header
                && ctx.read::<i32>(container + 84).await? == revision
                && ctx.read::<u64>(slot).await? == replicator
                && strong_stamp(ctx, replicator).await? == allocation,
            "Teleporter records changed during sampling"
        );
        Ok(positions)
    }

    #[cfg(test)]
    pub(super) async fn zipline_endpoints(&self) -> Result<Vec<[f64; 2]>> {
        Ok(endpoint_positions(&self.zipline_tracks().await?))
    }

    async fn zipline_tracks(&self) -> Result<Vec<ZiplineTrack>> {
        let ctx = &self.ctx;
        let target =
            self.record.zipline_subsystem.as_ref().context("Zipline manager unavailable")?;
        let address = target.address;
        let allocation = strong_stamp(ctx, address).await?;
        ensure!(
            allocation.basic == *target
                && ctx.read::<u64>(address + 32).await? == self.world_address()
        );
        let map = address
            + self.record.offset("Chimera.CrZiplineActorsManagerWorldSubsystem", "SplinesData")?;
        let header = bytes::<56>(ctx, map).await?;
        let count = count_at(&header, 8)?;
        ensure!(
            u32_at(&header, 40) as usize == count && u32_at(&header, 52) as usize <= count,
            "Zipline map metadata"
        );
        let words = count.div_ceil(32) * 4;
        let heap = u64_at(&header, 32);
        let mut flags = vec![0; words];
        if heap != 0 && words > 0 {
            ctx.read_buf(heap, &mut flags).await?;
        } else {
            ensure!(words <= 16, "Zipline bitmap exceeds inline storage");
            flags.copy_from_slice(&header[16..16 + words]);
        }
        let mut rows = vec![0; count * 64];
        if !rows.is_empty() {
            ctx.read_buf(u64_at(&header, 0), &mut rows).await?;
        }
        let mut tracks = Vec::new();
        for (index, row) in rows.as_chunks::<64>().0.iter().enumerate() {
            if flags[index / 8] & (1 << (index % 8)) == 0 {
                continue;
            }
            let actor = u64_at(row, 0);
            ensure!(actor >= 0x10000 && actor.is_multiple_of(8), "Invalid zipline map key");
            let ends = [8, 32].map(|offset| {
                [offset, offset + 8, offset + 16].map(|at| f64::from_bits(u64_at(row, at)))
            });
            ensure!(
                ends.iter().all(|&[x, y, z]| valid([x, y]) && z.is_finite() && z.abs() < 1e7),
                "Invalid zipline endpoint"
            );
            tracks.push(ZiplineTrack {
                actor,
                ends,
            });
        }
        ensure!(
            tracks.len() == count - u32_at(&header, 52) as usize,
            "Zipline allocation bitmap mismatch"
        );
        stable_payload(ctx, u64_at(&header, 0), &rows).await?;
        if heap != 0 {
            stable_payload(ctx, heap, &flags).await?;
        }
        ensure!(
            bytes::<56>(ctx, map).await? == header
                && strong_stamp(ctx, address).await? == allocation
                && ctx.read::<u64>(address + 32).await? == self.world_address()
        );
        Ok(tracks)
    }
}

fn endpoint_positions(tracks: &[ZiplineTrack]) -> Vec<[f64; 2]> {
    tracks.iter().flat_map(|track| track.ends.map(|[x, y, _]| [x, y])).collect()
}

pub(super) async fn bytes<const N: usize>(ctx: &Ctx, address: u64) -> Result<[u8; N]> {
    let mut result = [0; N];
    ctx.read_buf(address, &mut result).await?;
    Ok(result)
}
pub(super) async fn stable_payload(ctx: &Ctx, address: u64, before: &[u8]) -> Result<()> {
    if !before.is_empty() {
        let mut after = vec![0; before.len()];
        ctx.read_buf(address, &mut after).await?;
        ensure!(after == before, "Landmarks changed during sampling");
    }
    Ok(())
}
fn count_at(header: &[u8], offset: usize) -> Result<usize> {
    let count = u32_at(header, offset) as usize;
    let capacity = u32_at(header, offset + 4) as usize;
    ensure!(count <= LIMIT && count <= capacity && capacity <= LIMIT * 2, "Landmark array bounds");
    Ok(count)
}
pub(super) fn u32_at(row: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(row[offset..offset + 4].try_into().unwrap())
}
pub(super) fn u64_at(row: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(row[offset..offset + 8].try_into().unwrap())
}
fn valid(point: [f64; 2]) -> bool {
    point.iter().all(|value| value.is_finite() && value.abs() < 1e7)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn torn_building_reads_keep_recent_positions_but_confirmed_absence_clears_them() {
        let point = [12., 34.];
        let now = Instant::now();
        let mut cache = Cache::default();
        cache.update_buildings(
            now,
            [Some(vec![point]), Some(vec![point]), Some(vec![point])],
            Default::default(),
        );
        cache.update_buildings(
            now + Duration::from_secs(1),
            [None, Some(Vec::new()), Some(Vec::new())],
            Default::default(),
        );
        assert_eq!(cache.buildings, [vec![point], vec![], vec![]]);
        cache.update_buildings(
            now + Duration::from_secs(3),
            [None, None, None],
            Default::default(),
        );
        assert!(cache.buildings.iter().all(Vec::is_empty));
    }

    #[test]
    fn zipline_map_keeps_crossing_spans_and_bounds_dense_networks() {
        use starrupture_observation_model::compass::MAX_ZIPLINE_MAP_SEGMENTS;

        let track = |actor, a: [f64; 2], b: [f64; 2]| ZiplineTrack {
            actor,
            ends: [a, b].map(|[x, y]| [x, y, 0.]),
        };
        let crossing = track(1, [-400_000., 1.], [400_000., 1.]);
        let outside = track(2, [-400_000., 160_000.], [400_000., 160_000.]);
        let (segments, actors) = nearby_zipline_segments(&[outside, crossing], [0., 0.]);
        assert_eq!(actors, [1]);
        assert_eq!(segments.as_ref(), &[[[-400_000., 1.], [400_000., 1.]]]);

        let mut dense = vec![crossing, outside];
        dense.extend((0..MAX_ZIPLINE_MAP_SEGMENTS * 2).map(|i| {
            let y = i as f64 + 2.;
            track(i as u64 + 3, [-1_000., y], [1_000., y])
        }));
        let (segments, _) = nearby_zipline_segments(&dense, [0., 0.]);
        assert_eq!(segments.len(), MAX_ZIPLINE_MAP_SEGMENTS);
        assert_eq!(segments[0], [[-400_000., 1.], [400_000., 1.]]);
        assert_eq!(segments.last().unwrap()[0][1], MAX_ZIPLINE_MAP_SEGMENTS as f32);
    }

    #[test]
    fn zipline_holds_across_the_midpoint_and_switches_when_clearly_closer() {
        let a = [0., 0.];
        let b = [4000., 0.];
        let points = [a, b];
        assert_eq!(select_endpoint(&points, Some(a), [2050., 0.]), Some(a));
        assert_eq!(select_endpoint(&points, Some(a), [2600., 0.]), Some(b));
        assert_eq!(select_endpoint(&points, Some(b), [1950., 0.]), Some(b));
        assert_eq!(select_endpoint(&[a], Some(b), [3900., 0.]), Some(a));
        assert_eq!(select_endpoint(&[], Some(b), [3900., 0.]), None);
    }

    #[test]
    fn riding_uses_live_player_position_without_changing_the_endpoint_lock() {
        let a = [0., 0.];
        let b = [4000., 0.];
        let mut locked_zipline = Some(a);
        let cache = Cache {
            endpoints: vec![a, b],
            ..Cache::default()
        };
        assert_eq!(cache.nearest([2600., 25.], true, &mut locked_zipline)[2], Some([2600., 25.]));
        assert_eq!(locked_zipline, Some(a));
        assert_eq!(cache.nearest([3900., 0.], false, &mut locked_zipline)[2], Some(b));
    }
}
