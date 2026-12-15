//! Bounded zipline geometry from the local character's movement component, on supported public Update 3 builds.
use super::{Bindings, landmarks::ZiplineTrack, strong_stamp};
use crate::{RuntimeCache, path};
use anyhow::{Result, ensure};
use jmap_dumper::mem::Ctx;
use starrupture_observation_model::compass::{
    MAX_ZIPLINE_ADJACENT_SPANS, MAX_ZIPLINE_POINTS_PER_SPAN, ZiplineRoute,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const SPLINE_POINTS: u64 = 1352;
const COMPONENT_TO_WORLD: u64 = 496;
const POINT_BYTES: usize = 88;
const MAX_WORLD: f64 = 1e7;
const CURRENT: usize = 1;
const RAIL_CLASS: &str = "/Game/Chimera/Buildings/Zipline/ZipRail/BP_ZipRail.BP_ZipRail_C";
pub(super) const MAX_JOIN_GAP: f64 = 50.;
// At 50% zoom the 432 px minimap reaches about 119,400 units at its farthest
// rotated corner. Include the cache's 5,000-unit movement allowance.
const LOOKAHEAD: f64 = 125_000.;
const CACHE_TRAVEL: f64 = 5_000.;
const LINKS_PER_END: usize = (MAX_ZIPLINE_ADJACENT_SPANS - 3) / 2;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Ride {
    rail: u64,
    components: [u64; 3],
}

struct Span {
    points: Vec<[f32; 2]>,
    ends: [[f64; 3]; 2],
}

impl Span {
    fn opposite_end(&self, join: [f64; 3]) -> Option<usize> {
        match self.ends.map(|end| same_join(end, join)) {
            [true, false] => Some(1),
            [false, true] => Some(0),
            _ => None,
        }
    }

    fn inward_direction(&self, end: usize) -> [f64; 2] {
        let [x, y, _] = self.ends[end];
        let delta = |point: &[f32; 2]| [f64::from(point[0]) - x, f64::from(point[1]) - y];
        if end == 0 {
            self.points.iter().map(delta).find(|[dx, dy]| dx.hypot(*dy) > 1.)
        } else {
            self.points.iter().rev().map(delta).find(|[dx, dy]| dx.hypot(*dy) > 1.)
        }
        .unwrap_or_default()
    }

    fn same_endpoints(&self, other: &Self) -> bool {
        let [a, b] = self.ends;
        let [c, d] = other.ends;
        (same_join(a, c) && same_join(b, d)) || (same_join(a, d) && same_join(b, c))
    }
}

pub(super) fn same_join(a: [f64; 3], b: [f64; 3]) -> bool {
    (0..3).map(|axis| (a[axis] - b[axis]).powi(2)).sum::<f64>() <= MAX_JOIN_GAP.powi(2)
}

fn within([x, y]: [f64; 2], [px, py]: [f64; 2], radius: f64) -> bool {
    (x - px).powi(2) + (y - py).powi(2) <= radius.powi(2)
}

struct Entry {
    ride: Ride,
    at: Instant,
    player: [f64; 2],
    tracks: Option<Arc<[ZiplineTrack]>>,
    route: Option<Arc<ZiplineRoute>>,
    actors: Vec<u64>,
}

#[derive(Default)]
pub(super) struct Cache {
    entry: Option<Entry>,
    travelled: Vec<Vec<[f32; 2]>>,
}

impl Cache {
    pub(super) fn route_actors(&self) -> &[u64] {
        self.entry.as_ref().map_or(&[], |entry| entry.actors.as_slice())
    }

    pub(super) async fn sample(
        &mut self,
        ctx: &Ctx,
        base: &RuntimeCache,
        record: &Bindings,
        player: [f64; 2],
        tracks: Option<&Arc<[ZiplineTrack]>>,
    ) -> (bool, Option<Arc<ZiplineRoute>>) {
        let ride = match read_ride(ctx, base, record).await {
            Ok(Some(ride)) => ride,
            Ok(None) => {
                *self = Self::default();
                return (false, None);
            }
            Err(_) => return (false, None),
        };
        let components = ride.components;
        if components[CURRENT] == 0 {
            return (true, None);
        }
        if let Some(entry) = &self.entry
            && entry.ride == ride
            && entry.at.elapsed() < Duration::from_millis(500)
            && within(entry.player, player, CACHE_TRAVEL)
            && match (&entry.tracks, tracks) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
        {
            return (
                true,
                entry.route.as_ref().filter(|route| matches_player(route, player)).cloned(),
            );
        }

        let (mut route, actors) =
            match sample_route(ctx, ride, player, tracks.map_or(&[], |tracks| tracks)).await {
                Some((route, actors)) if matches_player(&route, player) => (Some(route), actors),
                _ => (None, Vec::new()),
            };
        if read_ride(ctx, base, record).await.ok().flatten() != Some(ride) {
            return (true, None);
        }
        if let Some(route) = &mut route {
            if let Some(entry) = &self.entry
                && entry.at.elapsed() < Duration::from_secs(2)
                && let Some(previous) = &entry.route
            {
                retain_travelled(&mut self.travelled, previous, route, player);
            } else {
                self.travelled.clear();
            }
        }
        let route = route.map(Arc::new);
        if route.is_some() {
            self.entry = Some(Entry {
                ride,
                at: Instant::now(),
                player,
                tracks: tracks.cloned(),
                route: route.clone(),
                actors,
            });
        }
        (true, route)
    }
}

async fn read_ride(ctx: &Ctx, base: &RuntimeCache, record: &Bindings) -> Result<Option<Ride>> {
    let controller = base.controller.address;
    let pawn_slot = controller + base.fields.pawn;
    let pawn: u64 = ctx.read(pawn_slot).await?;
    ensure!(pawn != 0 && ctx.read::<u64>(controller + base.fields.character).await? == pawn);
    let component_slot = pawn + record.offset("Engine.Character", "CharacterMovement")?;
    let movement: u64 = ctx.read(component_slot).await?;
    let owner = movement + record.offset("Engine.CharacterMovementComponent", "CharacterOwner")?;
    ensure!(movement != 0 && ctx.read::<u64>(owner).await? == pawn);
    let standard = movement + record.offset("Engine.CharacterMovementComponent", "MovementMode")?;
    let custom =
        movement + record.offset("Engine.CharacterMovementComponent", "CustomMovementMode")?;
    let modes = [ctx.read::<u8>(standard).await?, ctx.read::<u8>(custom).await?];
    // MOVE_Custom / CMOVE_Zipline. These slots are the game's own route selection.
    let riding = modes == [6, 3];
    let slots = [4616, 4624, 4632].map(|offset| movement + offset);
    let ride = if riding {
        Some(Ride {
            rail: ctx.read(movement + 4608).await?,
            components: [
                ctx.read(slots[0]).await?,
                ctx.read(slots[1]).await?,
                ctx.read(slots[2]).await?,
            ],
        })
    } else {
        None
    };
    if let Some(ride) = ride {
        ensure!(ctx.read::<u64>(movement + 4608).await? == ride.rail, "Zipline actor changed");
        for (slot, expected) in slots.into_iter().zip(ride.components) {
            ensure!(ctx.read::<u64>(slot).await? == expected, "Zipline span changed");
        }
    }
    ensure!(
        [ctx.read::<u8>(standard).await?, ctx.read::<u8>(custom).await?] == modes
            && ctx.read::<u64>(owner).await? == pawn
            && ctx.read::<u64>(component_slot).await? == movement
            && ctx.read::<u64>(controller + base.fields.character).await? == pawn
            && ctx.read::<u64>(pawn_slot).await? == pawn,
        "Zipline movement changed"
    );
    Ok(ride)
}

fn retain_travelled(
    travelled: &mut Vec<Vec<[f32; 2]>>,
    previous: &ZiplineRoute,
    route: &mut ZiplineRoute,
    player: [f64; 2],
) {
    if previous.current != route.current && !travelled.contains(&previous.current) {
        if travelled.len() == MAX_ZIPLINE_ADJACENT_SPANS {
            travelled.remove(0);
        }
        travelled.push(previous.current.clone());
    }
    // Keep a span if its bounding box overlaps the lookahead, including long spans
    // whose points may all be outside the viewport.
    travelled.retain(|span| {
        (0..2).all(|axis| {
            span.iter().any(|point| f64::from(point[axis]) <= player[axis] + LOOKAHEAD)
                && span.iter().any(|point| f64::from(point[axis]) >= player[axis] - LOOKAHEAD)
        })
    });
    for span in travelled.iter().rev() {
        if route.adjacent.len() == MAX_ZIPLINE_ADJACENT_SPANS {
            break;
        }
        if *span != route.current && !route.adjacent.contains(span) {
            route.adjacent.push(span.clone());
        }
    }
}

fn indexed_neighbor(
    tracks: &[ZiplineTrack],
    visited: &[u64],
    join: [f64; 3],
    inward: Option<[f64; 2]>,
) -> Option<u64> {
    let mut matches = tracks.iter().filter(|track| {
        if visited.contains(&track.actor) {
            return false;
        }
        let [a, b] = track.ends;
        let other = match [same_join(a, join), same_join(b, join)] {
            [true, false] => b,
            [false, true] => a,
            _ => return false,
        };
        // A movement spline may cover several rail actors. At its endpoints, discard
        // actors that lead back into the span so an outside continuation can be unique.
        inward.is_none_or(|[dx, dy]| dx * (other[0] - join[0]) + dy * (other[1] - join[1]) < 0.)
    });
    let actor = matches.next()?.actor;
    matches.next().is_none().then_some(actor)
}

async fn sample_route(
    ctx: &Ctx,
    ride: Ride,
    player: [f64; 2],
    tracks: &[ZiplineTrack],
) -> Option<(ZiplineRoute, Vec<u64>)> {
    let current = read_span(ctx, ride.components[CURRENT]).await.ok()?;
    let mut adjacent = Vec::new();
    for component in [ride.components[0], ride.components[2]] {
        if component != 0
            && component != ride.components[CURRENT]
            && let Ok(span) = read_span(ctx, component).await
            && (current.ends.iter().any(|&end| span.opposite_end(end).is_some())
                || (current
                    .ends
                    .iter()
                    .any(|&[x, y, _]| near_position(&span.points, [x, y], MAX_JOIN_GAP))
                    && span
                        .ends
                        .iter()
                        .any(|&[x, y, _]| near_position(&current.points, [x, y], MAX_JOIN_GAP))))
            && !adjacent.iter().any(|existing: &Span| existing.same_endpoints(&span))
        {
            adjacent.push(span);
        }
    }

    // The rail actor can still describe the boarding segment after the rider has moved on.
    // Use its links only while its spline agrees with the current movement spline.
    let mut anchor = None;
    let mut master = None;
    if let Ok(rail) = read_rail(ctx, ride.rail).await {
        if rail.component == ride.components[CURRENT] {
            anchor = Some(rail);
        } else if let Ok(span) = read_span(ctx, rail.component).await
            && (span.same_endpoints(&current)
                || (near_position(&span.points, player, 600.)
                    && current.points.iter().all(|point| {
                        near_position(&span.points, point.map(f64::from), MAX_JOIN_GAP)
                    })))
        {
            master = Some(span);
            anchor = Some(rail);
        }
    }
    let ends = master.as_ref().map_or(current.ends, |span| span.ends);
    let mut visited = [0; MAX_ZIPLINE_ADJACENT_SPANS];
    let mut visited_count = 0;
    let confirmed_actor = if anchor.is_some() {
        Some(ride.rail)
    } else {
        let [a, b] = current.ends;
        let mut exact = tracks.iter().filter(|track| {
            let [start, end] = track.ends;
            (same_join(a, start) && same_join(b, end)) || (same_join(a, end) && same_join(b, start))
        });
        exact.next().filter(|_| exact.next().is_none()).map(|track| track.actor)
    };
    if let Some(actor) = confirmed_actor {
        visited[0] = actor;
        visited_count = 1;
    }
    for (end, mut join) in ends.into_iter().enumerate() {
        let mut next = anchor.as_ref().map_or(0, |rail| rail.links[end]);
        for depth in 0..LINKS_PER_END {
            if depth > 0 && !within([join[0], join[1]], player, LOOKAHEAD) {
                break;
            }
            let seen = &visited[..visited_count];
            let candidate = if next != 0 && !seen.contains(&next) {
                read_joined_rail(ctx, next, join).await.ok().map(|rail| (next, rail))
            } else {
                None
            };
            let inward = (depth == 0 && anchor.is_none()).then(|| current.inward_direction(end));
            let (actor, (neighbor, span, exit)) = if let Some(candidate) = candidate {
                candidate
            } else if let Some(indexed) = indexed_neighbor(tracks, seen, join, inward)
                && indexed != next
                && let Ok(candidate) = read_joined_rail(ctx, indexed, join).await
            {
                (indexed, candidate)
            } else {
                break;
            };
            visited[visited_count] = actor;
            visited_count += 1;
            next = neighbor.links[exit];
            join = span.ends[exit];
            if !adjacent.iter().any(|existing| existing.same_endpoints(&span)) {
                adjacent.push(span);
            }
        }
    }
    if let Some(master) = master.filter(|span| !span.same_endpoints(&current)) {
        adjacent.push(master);
    }
    let mut paths = Vec::with_capacity(MAX_ZIPLINE_ADJACENT_SPANS);
    paths.extend(adjacent.into_iter().map(|span| span.points));
    Some((
        ZiplineRoute {
            current: current.points,
            adjacent: paths,
        },
        visited[..visited_count].to_vec(),
    ))
}

#[derive(PartialEq, Eq)]
struct Rail {
    component: u64,
    links: [u64; 2],
}

impl Rail {
    async fn read(ctx: &Ctx, address: u64) -> Result<Self> {
        Ok(Self {
            component: ctx.read(address + 1744).await?,
            links: [ctx.read(address + 1752).await?, ctx.read(address + 1760).await?],
        })
    }
}

async fn read_rail(ctx: &Ctx, address: u64) -> Result<Rail> {
    ensure!(address != 0);
    let allocation = strong_stamp(ctx, address).await?;
    ensure!(path(ctx, allocation.basic.class).await? == RAIL_CLASS);
    let rail = Rail::read(ctx, address).await?;
    ensure!(
        Rail::read(ctx, address).await? == rail && strong_stamp(ctx, address).await? == allocation
    );
    Ok(rail)
}

async fn read_joined_rail(ctx: &Ctx, address: u64, join: [f64; 3]) -> Result<(Rail, Span, usize)> {
    let rail = read_rail(ctx, address).await?;
    let span = read_span(ctx, rail.component).await?;
    let Some(exit) = span.opposite_end(join) else {
        anyhow::bail!("Zipline endpoints do not meet");
    };
    ensure!(read_rail(ctx, address).await? == rail);
    Ok((rail, span, exit))
}

async fn read_span(ctx: &Ctx, component: u64) -> Result<Span> {
    let allocation = strong_stamp(ctx, component).await?;
    ensure!(path(ctx, allocation.basic.class).await? == "/Script/Engine.SplineComponent");
    let mut header = [0; 16];
    let mut transform = [0; 96];
    ctx.read_buf(component + SPLINE_POINTS, &mut header).await?;
    ctx.read_buf(component + COMPONENT_TO_WORLD, &mut transform).await?;
    let pointer = u64::from_le_bytes(header[..8].try_into()?);
    let count = u32::from_le_bytes(header[8..12].try_into()?) as usize;
    let capacity = u32::from_le_bytes(header[12..].try_into()?) as usize;
    ensure!(
        pointer >= 0x10000
            && pointer.is_multiple_of(8)
            && (2..=MAX_ZIPLINE_POINTS_PER_SPAN).contains(&count)
            && (count..=256).contains(&capacity),
        "Zipline spline array bounds"
    );
    let mut data = vec![0; count * POINT_BYTES];
    ctx.read_buf(pointer, &mut data).await?;
    let points = tessellate(&data, &transform)?;

    let mut header_again = [0; 16];
    let mut transform_again = [0; 96];
    let mut data_again = vec![0; data.len()];
    ctx.read_buf(pointer, &mut data_again).await?;
    ctx.read_buf(component + SPLINE_POINTS, &mut header_again).await?;
    ctx.read_buf(component + COMPONENT_TO_WORLD, &mut transform_again).await?;
    ensure!(
        header == header_again
            && transform == transform_again
            && data == data_again
            && strong_stamp(ctx, component).await? == allocation,
        "Zipline spline changed during sampling"
    );
    Ok(points)
}

fn matches_player(route: &ZiplineRoute, player: [f64; 2]) -> bool {
    near_position(&route.current, player, 600.)
}

fn near_position(points: &[[f32; 2]], [x, y]: [f64; 2], tolerance: f64) -> bool {
    points.windows(2).any(|pair| {
        let [ax, ay] = pair[0].map(f64::from);
        let [bx, by] = pair[1].map(f64::from);
        let [dx, dy] = [bx - ax, by - ay];
        let length = dx * dx + dy * dy;
        let t = if length > 0. {
            (((x - ax) * dx + (y - ay) * dy) / length).clamp(0., 1.)
        } else {
            0.
        };
        (x - ax - dx * t).hypot(y - ay - dy * t) <= tolerance
    })
}

fn double(bytes: &[u8], at: usize) -> f64 {
    f64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

fn vector(bytes: &[u8], at: usize) -> [f64; 3] {
    [at, at + 8, at + 16].map(|at| double(bytes, at))
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn tessellate(rows: &[u8], transform: &[u8; 96]) -> Result<Span> {
    let quaternion = vector(transform, 0);
    let w = double(transform, 24);
    let translation = vector(transform, 32);
    let scale = vector(transform, 64);
    let norm = quaternion.into_iter().map(|v| v * v).sum::<f64>() + w * w;
    ensure!(
        (0.999..=1.001).contains(&norm)
            && translation.iter().all(|v| v.abs() < MAX_WORLD)
            && scale.iter().all(|v| (0.001..=1000.).contains(&v.abs())),
        "Invalid zipline world transform"
    );
    let (points, remainder) = rows.as_chunks::<POINT_BYTES>();
    ensure!(remainder.is_empty() && (2..=MAX_ZIPLINE_POINTS_PER_SPAN).contains(&points.len()));
    let steps = ((MAX_ZIPLINE_POINTS_PER_SPAN - 1) / (points.len() - 1)).min(16);
    let mut result = Vec::with_capacity(1 + (points.len() - 1) * steps);
    let world_point = |position: [f64; 3]| -> Result<[f64; 3]> {
        let scaled = std::array::from_fn(|axis| position[axis] * scale[axis]);
        let twice_cross = cross(quaternion, scaled).map(|v| v * 2.);
        let rotated = cross(quaternion, twice_cross);
        let world = [0, 1, 2]
            .map(|axis| translation[axis] + scaled[axis] + w * twice_cross[axis] + rotated[axis]);
        ensure!(world.iter().all(|v| v.abs() < MAX_WORLD), "Invalid zipline point");
        Ok(world)
    };
    let ends =
        [world_point(vector(&points[0], 8))?, world_point(vector(points.last().unwrap(), 8))?];
    let mut push_world = |position| -> Result<()> {
        let [x, y, _] = world_point(position)?;
        result.push([x as f32, y as f32]);
        Ok(())
    };
    push_world(vector(&points[0], 8))?;
    for pair in points.windows(2) {
        let a = &pair[0];
        let b = &pair[1];
        let key = |point: &[u8; POINT_BYTES]| {
            f64::from(f32::from_le_bytes(point[..4].try_into().unwrap()))
        };
        let interval = key(b) - key(a);
        ensure!(interval.is_finite() && interval > 0., "Invalid zipline spline keys");
        let p0 = vector(a, 8);
        let p1 = vector(b, 8);
        match a[80] {
            0 => push_world(p1)?,
            1 | 3..=5 if steps >= 2 => {
                let m0 = vector(a, 56);
                let m1 = vector(b, 32);
                for step in 1..steps {
                    let t = step as f64 / steps as f64;
                    let t2 = t * t;
                    let t3 = t2 * t;
                    push_world(std::array::from_fn(|axis| {
                        (2. * t3 - 3. * t2 + 1.) * p0[axis]
                            + (t3 - 2. * t2 + t) * m0[axis] * interval
                            + (-2. * t3 + 3. * t2) * p1[axis]
                            + (t3 - t2) * m1[axis] * interval
                    }))?;
                }
                push_world(p1)?;
            }
            _ => anyhow::bail!("Unsupported zipline interpolation"),
        }
    }
    Ok(Span {
        points: result,
        ends,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_span_switch_preserves_the_rail_behind_until_it_leaves_range() {
        let mut travelled = Vec::new();
        let prior = ZiplineRoute {
            current: vec![[-5000., 0.], [0., 0.]],
            adjacent: Vec::new(),
        };
        let mut route = ZiplineRoute {
            current: vec![[0., 0.], [5000., 0.]],
            adjacent: Vec::new(),
        };
        retain_travelled(&mut travelled, &prior, &mut route, [100., 0.]);
        assert_eq!(route.adjacent.as_slice(), std::slice::from_ref(&prior.current));
        route.adjacent.clear();
        retain_travelled(&mut travelled, &prior, &mut route, [LOOKAHEAD + 1., 0.]);
        assert!(route.adjacent.is_empty());
    }

    #[test]
    fn endpoint_index_requires_an_unambiguous_join_at_the_same_height() {
        let join = [0., 0., 0.];
        let tracks = [
            ZiplineTrack {
                actor: 1,
                ends: [join, [-5000., 0., 0.]],
            },
            ZiplineTrack {
                actor: 2,
                ends: [[10., 0., 0.], [5000., 0., 0.]],
            },
            ZiplineTrack {
                actor: 3,
                ends: [[0., 0., 500.], [5000., 0., 500.]],
            },
            ZiplineTrack {
                actor: 4,
                ends: [join, [0., 5000., 0.]],
            },
        ];
        assert_eq!(indexed_neighbor(&tracks[..3], &[1], join, None), Some(2));
        assert_eq!(indexed_neighbor(&tracks, &[1], join, None), None);
        // Without a reliable actor reference, the active spline itself excludes the
        // preceding rail on the same span. A different elevation stays excluded.
        assert_eq!(indexed_neighbor(&tracks, &[], join, Some([-1., 0.])), Some(2));
        assert_eq!(indexed_neighbor(&tracks, &[], join, Some([1., 0.])), Some(1));
    }

    #[test]
    fn straight_and_curved_spans_use_the_native_world_transform() {
        fn put(bytes: &mut [u8], at: usize, value: f64) {
            bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
        }
        let mut rows = [0; POINT_BYTES * 2];
        rows[POINT_BYTES..POINT_BYTES + 4].copy_from_slice(&2.0f32.to_le_bytes());
        put(&mut rows, POINT_BYTES + 8, 100.);
        put(&mut rows, 64, 100.);
        put(&mut rows, POINT_BYTES + 40, -100.);
        let mut transform = [0; 96];
        put(&mut transform, 16, std::f64::consts::FRAC_1_SQRT_2);
        put(&mut transform, 24, std::f64::consts::FRAC_1_SQRT_2);
        put(&mut transform, 32, 1000.);
        put(&mut transform, 40, 2000.);
        for at in [64, 72, 80] {
            put(&mut transform, at, 1.);
        }
        assert_eq!(tessellate(&rows, &transform).unwrap().points, [[1000., 2000.], [1000., 2100.]]);
        rows[80] = 3;
        let curve = tessellate(&rows, &transform).unwrap();
        assert_eq!(curve.points[8], [950., 2050.]);
        assert_eq!(curve.points.last(), Some(&[1000., 2100.]));
    }
}
