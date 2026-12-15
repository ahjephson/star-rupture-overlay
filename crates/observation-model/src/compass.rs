//! Independent navigation evidence and horizontal compass geometry.
use serde::Serialize;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
#[derive(Default)]
pub struct Control {
    configured: AtomicBool,
    sampling: AtomicBool,
    minimap: AtomicBool,
    fog_of_war: AtomicBool,
    wide_minimap: AtomicBool,
    hide_underground_caves: AtomicBool,
    quartz_targets: Mutex<Arc<[[f64; 2]]>>,
}
impl Control {
    pub fn set_minimap(&self, enabled: bool) {
        self.minimap.store(enabled, Ordering::Relaxed);
    }
    pub fn set_underground_caves(&self, enabled: bool) {
        self.hide_underground_caves.store(!enabled, Ordering::Relaxed);
    }
    pub fn underground_caves_enabled(&self) -> bool {
        !self.hide_underground_caves.load(Ordering::Relaxed)
    }
    pub fn set_quartz_targets(&self, targets: &[[f64; 2]]) {
        const MAX_TARGETS: usize = 12;
        let targets = &targets[..targets.len().min(MAX_TARGETS)];
        let mut latest = self.quartz_targets.lock().unwrap_or_else(|error| error.into_inner());
        if latest.as_ref() != targets {
            *latest = targets.into();
        }
    }
    pub fn quartz_targets(&self) -> Arc<[[f64; 2]]> {
        self.quartz_targets.lock().unwrap_or_else(|error| error.into_inner()).clone()
    }
    pub fn minimap_enabled(&self) -> bool {
        self.minimap.load(Ordering::Relaxed)
    }
    pub fn set_fog_of_war(&self, enabled: bool) {
        self.fog_of_war.store(enabled, Ordering::Relaxed);
    }
    pub fn set_wide_minimap(&self, wide: bool) {
        self.wide_minimap.store(wide, Ordering::Relaxed);
    }
    pub fn wide_minimap(&self) -> bool {
        self.wide_minimap.load(Ordering::Relaxed)
    }
    pub fn fog_of_war_enabled(&self) -> bool {
        self.fog_of_war.load(Ordering::Relaxed)
    }
    /// Prepare metadata while configured, independently of gameplay visibility.
    pub fn configure(&self, enabled: bool) {
        self.configured.store(enabled, Ordering::Relaxed);
    }
    pub fn should_prepare(&self) -> bool {
        self.configured.load(Ordering::Relaxed) || self.enabled()
    }
    pub fn set(&self, enabled: bool) {
        self.sampling.store(enabled, Ordering::Relaxed);
    }
    pub fn enabled(&self) -> bool {
        self.sampling.load(Ordering::Relaxed)
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum TerrainLayer {
    Initial,
    Expanded,
}

pub const MAX_ZIPLINE_POINTS_PER_SPAN: usize = 64;
pub const MAX_ZIPLINE_ADJACENT_SPANS: usize = 51;
pub const MAX_ZIPLINE_MAP_SEGMENTS: usize = 192;
pub type ZiplineSegment = [[f32; 2]; 2];

/// Indices into the zipline segments published with the same sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ZiplineHighlight([u64; MAX_ZIPLINE_MAP_SEGMENTS.div_ceil(64)]);

impl ZiplineHighlight {
    pub fn insert(&mut self, index: usize) {
        if let Some(word) = self.0.get_mut(index / 64) {
            *word |= 1 << (index % 64);
        }
    }

    pub fn contains(self, index: usize) -> bool {
        self.0.get(index / 64).is_some_and(|word| word & (1 << (index % 64)) != 0)
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct ZiplineRoute {
    pub current: Vec<[f32; 2]>,
    pub adjacent: Vec<Vec<[f32; 2]>>,
}

impl ZiplineRoute {
    pub(crate) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + 2 * std::mem::size_of::<usize>()
            + self.adjacent.capacity() * std::mem::size_of::<Vec<[f32; 2]>>()
            + self
                .spans()
                .map(|span| span.capacity() * std::mem::size_of::<[f32; 2]>())
                .sum::<usize>()
    }

    fn spans(&self) -> impl Iterator<Item = &Vec<[f32; 2]>> {
        std::iter::once(&self.current).chain(self.adjacent.iter())
    }
}

pub const FOG_TILE_SIDE: usize = 128;
pub const FOG_MAP_TILES: usize = 6;
pub const MAP_TILE_WORLD_UNITS: f64 = 100_000.;
pub const MAP_PIVOT: [f64; 2] = [-480_000., -380_000.];
pub const MINIMAP_WIDE_TILE_COUNT: usize = 4;

/// The player position is in continuous map-tile coordinates. The widest
/// rotated view reaches less than 1.25 tiles from its center on each axis.
pub fn wide_minimap_origin(local: [f64; 2]) -> [usize; 2] {
    local
        .map(|value| ((value - 1.25).floor() as usize).min(FOG_MAP_TILES - MINIMAP_WIDE_TILE_COUNT))
}

#[derive(Debug, PartialEq, Eq)]
pub struct FogMask {
    first_tile: [usize; 2],
    tiles_per_side: usize,
    revealed: Box<[u8]>,
}

impl FogMask {
    pub fn new(world: [f64; 2]) -> Option<Self> {
        Self::for_minimap(world, false)
    }

    pub fn for_minimap(world: [f64; 2], wide: bool) -> Option<Self> {
        let local =
            std::array::from_fn::<_, 2, _>(|i| (world[i] - MAP_PIVOT[i]) / MAP_TILE_WORLD_UNITS);
        if !local.iter().all(|&v| (0.0..FOG_MAP_TILES as f64).contains(&v)) {
            return None;
        }
        let (first_tile, tiles_per_side) = if wide {
            (wide_minimap_origin(local), MINIMAP_WIDE_TILE_COUNT)
        } else {
            (local.map(|v| (v as usize).saturating_sub(1).min(FOG_MAP_TILES - 3)), 3)
        };
        let width = FOG_TILE_SIDE * tiles_per_side;
        Some(Self {
            first_tile,
            tiles_per_side,
            revealed: vec![0; width * width / 8].into_boxed_slice(),
        })
    }

    pub fn tiles(&self) -> impl Iterator<Item = [usize; 2]> + use<> {
        let [x, y] = self.first_tile;
        let width = self.tiles_per_side;
        (0..width * width).map(move |i| [x + i % width, y + i / width])
    }

    pub fn set_tile(&mut self, [x, y]: [usize; 2], data: &[u8]) -> bool {
        let index = |v: usize, i: usize| {
            v.checked_sub(self.first_tile[i]).filter(|&n| n < self.tiles_per_side)
        };
        let (Some(x), Some(y)) = (index(x, 0), index(y, 1)) else {
            return false;
        };
        if data.len() != FOG_TILE_SIDE * FOG_TILE_SIDE || data.iter().any(|&b| b != 0 && b != 255) {
            return false;
        }
        let width = self.tiles_per_side * FOG_TILE_SIDE;
        for (row, cells) in data.as_chunks::<FOG_TILE_SIDE>().0.iter().enumerate() {
            let offset = ((y * FOG_TILE_SIDE + row) * width + x * FOG_TILE_SIDE) / 8;
            for (i, group) in cells.as_chunks::<8>().0.iter().enumerate() {
                self.revealed[offset + i] =
                    group.iter().enumerate().fold(0, |bits, (i, &value)| bits | ((value & 1) << i));
            }
        }
        true
    }

    pub fn revealed(&self, [x, y]: [i32; 2]) -> bool {
        let x = x - (self.first_tile[0] * FOG_TILE_SIDE) as i32;
        let y = y - (self.first_tile[1] * FOG_TILE_SIDE) as i32;
        let width = self.tiles_per_side * FOG_TILE_SIDE;
        if !(0..width as i32).contains(&x) || !(0..width as i32).contains(&y) {
            return false;
        }
        let index = y as usize * width + x as usize;
        (self.revealed[index / 8] & (1 << (index % 8))) != 0
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + 2 * std::mem::size_of::<usize>() + self.revealed.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuartzCave {
    pub entrance: [f64; 2],
    pub status: QuartzStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuartzStatus {
    Unknown,
    Remaining,
    Depleted,
}

#[derive(Clone, Debug, Serialize)]
pub struct Sample {
    #[serde(skip)]
    pub quartz_caves: std::sync::Arc<[QuartzCave]>,
    pub riding_zipline: bool,
    pub zipline_route: Option<std::sync::Arc<ZiplineRoute>>,
    /// Nearby segments from the live zipline registry, represented by their endpoints.
    #[serde(skip)]
    pub zipline_segments: Arc<[ZiplineSegment]>,
    #[serde(skip)]
    pub zipline_highlight: ZiplineHighlight,
    pub landmark_unlocked: [bool; 4],
    #[serde(skip)]
    pub landmarks_known: bool,
    pub landmarks: [Option<[f64; 2]>; 4],
    pub terrain_layer: Option<TerrainLayer>,
    #[serde(skip)]
    pub fog: Option<std::sync::Arc<FogMask>>,
    pub started_ms: u64,
    pub finished_ms: u64,
    pub heading: f64,
    /// Bearing of the local character, independent of the active camera.
    pub map_heading: Option<f64>,
    pub map_position: Option<[f64; 2]>,
    pub pin: Option<Pin>,
    pub pin_known: bool,
    pub map_unlocked: Option<bool>,
    pub menu_open: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Pin {
    pub position: [f64; 2],
    pub bearing: f64,
    pub metres: f64,
}
impl Sample {
    pub fn valid(&self, now: u64) -> bool {
        self.started_ms <= self.finished_ms
            && self.finished_ms <= now
            && self.finished_ms - self.started_ms <= 100
            && now - self.finished_ms <= 250
            && self.heading.is_finite()
            && (0.0..360.0).contains(&self.heading)
            && self.map_heading.is_none_or(|heading| (0.0..360.0).contains(&heading))
            && self.map_position.is_none_or(|p| p.iter().all(|v| v.is_finite() && v.abs() < 1e7))
            && self.zipline_segments.len() <= MAX_ZIPLINE_MAP_SEGMENTS
            && self
                .zipline_segments
                .iter()
                .flatten()
                .flatten()
                .all(|v| v.is_finite() && v.abs() < 1e7)
            && self.zipline_route.as_ref().is_none_or(|route| {
                self.riding_zipline
                    && route.adjacent.len() <= MAX_ZIPLINE_ADJACENT_SPANS
                    && route.spans().all(|points| {
                        (2..=MAX_ZIPLINE_POINTS_PER_SPAN).contains(&points.len())
                            && points.iter().flatten().all(|v| v.is_finite() && v.abs() < 1e7)
                    })
            })
            && (self.pin_known || self.pin.is_none())
            && self.pin.is_none_or(|p| {
                p.position.iter().all(|v| v.is_finite() && v.abs() < 1e7)
                    && p.bearing.is_finite()
                    && (0.0..360.0).contains(&p.bearing)
                    && p.metres.is_finite()
                    && (0.0..=300000.0).contains(&p.metres)
            })
    }
}
pub fn relative(bearing: f64, heading: f64) -> f64 {
    (bearing - heading + 180.0).rem_euclid(360.0) - 180.0
}
pub fn bearing(dx: f64, dy: f64) -> f64 {
    (dy.atan2(dx).to_degrees() + 90.0).rem_euclid(360.0)
}
/// Horizontal proximity latch with separate arrival/departure thresholds.
#[derive(Clone, Copy, Default)]
pub struct Arrival {
    target: Option<[u64; 2]>,
    arrived: bool,
}
impl Arrival {
    pub fn update(&mut self, pin: Option<Pin>) -> bool {
        self.update_with(pin, 25., 35.)
    }
    pub fn update_with(&mut self, pin: Option<Pin>, arrival: f64, departure: f64) -> bool {
        if !arrival.is_finite() || !departure.is_finite() || arrival <= 0. || departure <= arrival {
            *self = Self::default();
            return false;
        }
        let Some(pin) = pin.filter(|p| p.metres.is_finite() && p.metres >= 0.) else {
            *self = Self::default();
            return false;
        };
        let key = pin.position.map(f64::to_bits);
        if self.target != Some(key) {
            self.arrived = false;
            self.target = Some(key);
        }
        self.arrived = if self.arrived {
            pin.metres <= departure
        } else {
            pin.metres <= arrival
        };
        self.arrived
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn configured_compass_prepares_while_gameplay_sampling_is_hidden() {
        let control = Control::default();
        assert!(!control.should_prepare());
        control.configure(true);
        assert!(control.should_prepare());
        assert!(!control.enabled());
        control.set(true);
        assert!(control.enabled());
        control.set(false);
        assert!(control.should_prepare());
        control.configure(false);
        assert!(!control.should_prepare());
        // Existing finite diagnostics can request sampling directly.
        control.set(true);
        assert!(control.should_prepare());
    }
    #[test]
    fn arrival_has_hysteresis_and_resets_for_replaced_or_missing_pins() {
        let mut a = Arrival::default();
        let pin = Pin {
            position: [1., 2.],
            bearing: 0.,
            metres: 25.,
        };
        assert!(a.update(Some(pin)));
        assert!(a.update(Some(Pin {
            metres: 34.,
            ..pin
        })));
        assert!(!a.update(Some(Pin {
            metres: 36.,
            ..pin
        })));
        assert!(!a.update(Some(Pin {
            metres: 26.,
            ..pin
        })));
        assert!(a.update(Some(pin)));
        assert!(!a.update(Some(Pin {
            position: [3., 4.],
            metres: 26.,
            ..pin
        })));
        assert!(a.update(Some(pin)));
        assert!(!a.update(None));
    }
    use super::*;
    #[test]
    fn compass_wraps_and_cardinal_axes_match_world() {
        assert_eq!(relative(1., 359.), 2.);
        assert_eq!(relative(359., 1.), -2.);
        assert_eq!(bearing(0., -1.), 0.);
        assert_eq!(bearing(1., 0.), 90.);
        assert_eq!(bearing(0., 1.), 180.);
        assert_eq!(bearing(-1., 0.), 270.);
    }
    #[test]
    fn navigation_rejects_stale_torn_and_nonfinite_evidence() {
        let s = Sample {
            fog: None,
            terrain_layer: None,
            landmarks: [None; 4],
            landmark_unlocked: [false; 4],
            landmarks_known: false,
            quartz_caves: Default::default(),
            riding_zipline: false,
            zipline_route: None,
            zipline_segments: Default::default(),
            zipline_highlight: Default::default(),
            map_position: None,
            map_heading: None,
            started_ms: 1000,
            finished_ms: 1005,
            heading: 0.,
            pin: None,
            pin_known: true,
            map_unlocked: None,
            menu_open: false,
        };
        assert!(s.valid(1010));
        assert!(!s.valid(1300));
        assert!(!s.valid(1004));
        assert!(
            !Sample {
                heading: f64::NAN,
                ..s.clone()
            }
            .valid(1010)
        );
        assert!(
            !Sample {
                started_ms: 800,
                ..s.clone()
            }
            .valid(1010)
        );
        assert!(
            !Sample {
                pin: Some(Pin {
                    position: [0., 0.],
                    bearing: 0.,
                    metres: -1.
                }),
                ..s.clone()
            }
            .valid(1010)
        );
    }
}

#[cfg(test)]
mod configurable_arrival_tests {
    use super::*;
    #[test]
    fn configured_boundaries_and_invalid_settings_preserve_safe_latch_behavior() {
        let mut arrival = Arrival::default();
        let at = |metres| {
            Some(Pin {
                position: [1., 2.],
                bearing: 0.,
                metres,
            })
        };
        assert!(!arrival.update_with(at(50.1), 50., 65.));
        assert!(arrival.update_with(at(50.), 50., 65.));
        assert!(arrival.update_with(at(65.), 50., 65.));
        assert!(!arrival.update_with(at(65.1), 50., 65.));
        assert!(!arrival.update_with(at(60.), 50., 65.));
        assert!(!arrival.update_with(at(1.), f64::NAN, 65.));
        assert!(!arrival.update_with(at(1.), 65., 50.));
        assert!(arrival.update_with(at(25.), 25., 35.));
        assert!(arrival.update_with(at(35.), 25., 35.));
        assert!(!arrival.update_with(at(35.1), 25., 35.));
    }
}
