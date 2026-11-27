//! Opt-in test minimap. The UI only composites completed tiles.
use super::{Result, Sample, Surface, focused, wide};
use starrupture_assets::minimap::{ICON_SIZE, TILE_SIZE, Terrain, Tile, game_paks};
use starrupture_observation_model::compass::TerrainLayer;
use std::{
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::Instant,
};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::*};

const MIN_SIDE: i32 = 224;
const TILE: i32 = TILE_SIZE as i32;
const MAX_SIDE: i32 = 432;
const MAP_PIVOT: [f64; 2] = [-480000., -380000.];
const WORLD_UNITS_PER_TILE: f64 = 100000.;

type Pixels = Arc<[u8]>;
type Image = (Tile, Pixels);

#[derive(Default)]
struct State {
    wanted: Vec<Tile>,
    layer: Option<TerrainLayer>,
    tiles: Vec<Image>,
    icons: Option<[Pixels; 2]>,
    revision: u64,
    stopping: bool,
}

impl State {
    fn select_layer(&mut self, layer: TerrainLayer) -> bool {
        if self.layer == Some(layer) {
            return false;
        }
        self.layer = Some(layer);
        self.tiles.clear();
        self.revision += 1;
        true
    }

    fn publish(&mut self, layer: TerrainLayer, tile: Tile, pixels: Pixels) {
        if self.layer == Some(layer) && self.wanted.contains(&tile) {
            self.tiles.retain(|(key, _)| self.wanted.contains(key));
            self.tiles.push((tile, pixels));
            self.revision += 1;
        }
    }
}

struct Worker {
    paks: PathBuf,
    shared: Arc<(Mutex<State>, Condvar)>,
    join: Option<JoinHandle<()>>,
}
impl Worker {
    fn new(paks: PathBuf) -> std::io::Result<Self> {
        let shared = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let (worker, path) = (shared.clone(), paks.clone());
        let join = thread::Builder::new().name("minimap-tiles".into()).spawn(move || {
            if let Err(error) = load_tiles(&path, &worker) {
                eprintln!("Minimap unavailable: {error:#}");
            }
        })?;
        Ok(Self {
            paks,
            shared,
            join: Some(join),
        })
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let (state, wake) = &*self.shared;
        if let Ok(mut state) = state.lock() {
            state.stopping = true;
            wake.notify_one();
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}
fn load_tiles(paks: &Path, shared: &(Mutex<State>, Condvar)) -> anyhow::Result<()> {
    let mut terrain = Terrain::open(paks)?;
    let icons = terrain.icons()?.map(Arc::from);
    let (state, wake) = shared;
    let mut guard = state.lock().map_err(|_| anyhow::anyhow!("Minimap cache unavailable"))?;
    guard.icons = Some(icons);
    loop {
        guard = wake
            .wait_while(guard, |s| !s.stopping && missing(s).is_none())
            .map_err(|_| anyhow::anyhow!("Minimap cache unavailable"))?;
        if guard.stopping {
            return Ok(());
        }
        let (Some(tile), Some(layer)) = (missing(&guard), guard.layer) else {
            continue;
        };
        drop(guard);
        let started = Instant::now();
        let pixels = Arc::from(terrain.tile(layer, tile)?);
        eprintln!(
            "Minimap tile {},{} decoded in {:.2} ms",
            tile.0,
            tile.1,
            started.elapsed().as_secs_f64() * 1000.
        );
        guard = state.lock().map_err(|_| anyhow::anyhow!("Minimap cache unavailable"))?;
        guard.publish(layer, tile, pixels);
    }
}
fn missing(state: &State) -> Option<Tile> {
    state.wanted.iter().copied().find(|tile| !state.tiles.iter().any(|(key, _)| key == tile))
}

#[derive(Clone, Copy, PartialEq)]
struct Frame {
    side: i32,
    center: [i32; 2],
    heading: i32,
    pin: Option<[i32; 2]>,
    revision: u64,
}

#[derive(Default)]
pub(super) struct Panel {
    window: HWND,
    surface: Option<Surface>,
    worker: Option<Worker>,
    last: Option<(Frame, POINT)>,
    tile: Option<Tile>,
    max_draw_ms: f64,
}
impl Drop for Panel {
    fn drop(&mut self) {
        if !self.window.is_null() {
            // SAFETY: Only the UI-thread owner destroys its private window.
            unsafe { DestroyWindow(self.window) };
        }
    }
}
impl Panel {
    pub(super) fn hide(&self) {
        if !self.window.is_null() {
            // SAFETY: The window belongs to this UI-thread panel.
            unsafe { ShowWindow(self.window, SW_HIDE) };
        }
    }
    pub(super) fn follow(&self, game: HWND) {
        if !self.window.is_null() && self.last.is_some() {
            // SAFETY: Borrow only this panel's retained handle for a visibility query.
            if unsafe { IsWindowVisible(self.window) } != 0 {
                crate::stacking::follow_game(self.window, game);
            }
        }
    }
    pub(super) fn update(
        &mut self,
        game: HWND,
        sample: Option<Sample>,
        executable: &Path,
    ) -> Result<()> {
        let now = starrupture_wave_core::formatting::now_ms().max(0) as u64;
        let Some(sample) =
            sample.filter(|s| s.valid(now) && !s.menu_open && s.map_unlocked == Some(true))
        else {
            self.hide();
            return Ok(());
        };
        let (Some(center), Some(layer)) =
            (sample.map_position.and_then(project), sample.terrain_layer)
        else {
            self.hide();
            return Ok(());
        };
        let mut rect = RECT::default();
        let mut origin = POINT::default();
        // SAFETY: The HWND is borrowed and the initialized output structures live through the queries.
        if unsafe { GetClientRect(game, &mut rect) == 0 || ClientToScreen(game, &mut origin) == 0 }
            || !focused(game)
        {
            self.hide();
            return Ok(());
        }
        let Some((side, dest)) = layout(rect, origin) else {
            self.hide();
            return Ok(());
        };
        let Some(paks) = game_paks(executable) else {
            self.hide();
            return Ok(());
        };
        if self.worker.as_ref().is_none_or(|w| w.paks != paks) {
            self.worker = Some(Worker::new(paks)?);
            self.last = None;
        }
        let Some(worker) = &self.worker else {
            return Ok(());
        };
        let tile = tile_at(center);
        let (state, wake) = &*worker.shared;
        let Ok(mut state) = state.try_lock() else {
            return Ok(());
        };
        if state.select_layer(layer) {
            eprintln!("Minimap terrain layer: {layer:?}");
        }
        if state.wanted.first() != Some(&tile) {
            state.wanted = wanted_tiles(center);
        }
        if missing(&state).is_some() {
            wake.notify_one();
        }
        let Some(icons) = state.icons.clone() else {
            return Ok(());
        };
        let frame = Frame {
            side,
            center,
            heading: sample.heading.round() as i32,
            pin: sample.pin.and_then(|p| project(p.position)),
            revision: state.revision,
        };
        let tiles = state.tiles.clone();
        drop(state);
        if tiles.is_empty() || (self.last.is_none() && !tiles.iter().any(|(key, _)| *key == tile)) {
            self.hide();
            return Ok(());
        }
        if self
            .last
            .is_none_or(|(previous, pos)| previous != frame || pos.x != dest.x || pos.y != dest.y)
        {
            let started = Instant::now();
            self.draw(frame, &tiles, &icons, dest)?;
            if self.tile != Some(tile) {
                let ready = tiles.iter().any(|(key, _)| *key == tile);
                if let Some(previous) = self.tile {
                    eprintln!(
                        "Minimap crossed {},{} to {},{} (ready: {ready}, previous peak draw: {:.2} ms)",
                        previous.0, previous.1, tile.0, tile.1, self.max_draw_ms
                    );
                } else {
                    eprintln!("Minimap current tile {},{}", tile.0, tile.1);
                }
                self.tile = Some(tile);
                self.max_draw_ms = 0.;
            }
            self.max_draw_ms = self.max_draw_ms.max(started.elapsed().as_secs_f64() * 1000.);
            self.last = Some((frame, dest));
        }
        if focused(game) {
            crate::stacking::follow_game(self.window, game);
        } else {
            self.hide();
        }
        Ok(())
    }

    fn draw(
        &mut self,
        frame: Frame,
        tiles: &[Image],
        icons: &[Pixels; 2],
        dest: POINT,
    ) -> Result<()> {
        if self.window.is_null() {
            // SAFETY: Both temporary strings are terminated and live during window creation.
            self.window = unsafe {
                CreateWindowExW(
                    crate::stacking::EXTENDED_STYLE,
                    wide("STATIC").as_ptr(),
                    wide("StarRupture minimap").as_ptr(),
                    WS_POPUP,
                    dest.x,
                    dest.y,
                    frame.side,
                    frame.side,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                )
            };
            if self.window.is_null() {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        if self.surface.as_ref().is_none_or(|surface| surface.width != frame.side) {
            self.surface = Some(Surface::new(frame.side, frame.side)?);
        }
        let Some(surface) = &mut self.surface else {
            return Ok(());
        };
        compose(&mut surface.pixels, frame, tiles, icons);
        let size = SIZE {
            cx: frame.side,
            cy: frame.side,
        };
        let source = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: The selected DIB holds the full disjoint pixel buffer, and GDI is flushed
        // before we write to it. The synchronous update borrows initialized arguments only.
        let status = unsafe {
            GdiFlush();
            std::ptr::copy_nonoverlapping(
                surface.pixels.as_ptr(),
                surface.bits.as_ptr(),
                surface.pixels.len(),
            );
            UpdateLayeredWindow(
                self.window,
                null_mut(),
                &dest,
                &size,
                surface.dc,
                &source,
                0,
                &blend,
                ULW_ALPHA,
            )
        };
        if status == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }
}

fn layout(rect: RECT, origin: POINT) -> Option<(i32, POINT)> {
    if rect.right < MIN_SIDE * 2 || rect.bottom < MIN_SIDE * 2 {
        return None;
    }
    let side = (rect.bottom * 18 / 100).clamp(MIN_SIDE, MAX_SIDE);
    // StarRupture anchors the player status at the lower left using height-relative margins.
    let left_inset = rect.bottom * 49 / 1000;
    let status_reserve = rect.bottom * 18 / 100;
    Some((
        side,
        POINT {
            x: origin.x + left_inset,
            y: origin.y + rect.bottom - status_reserve - side,
        },
    ))
}

fn project(world: [f64; 2]) -> Option<[i32; 2]> {
    let pixel =
        std::array::from_fn(|i| (world[i] - MAP_PIVOT[i]) * f64::from(TILE) / WORLD_UNITS_PER_TILE);
    pixel
        .iter()
        .all(|v| (0.0..f64::from(TILE * 6)).contains(v))
        .then(|| pixel.map(|v| (v.floor() as i32).min(TILE * 6 - 1)))
}
fn tile_at([x, y]: [i32; 2]) -> Tile {
    ((x / TILE) as usize, (y / TILE) as usize)
}
fn wanted_tiles(center: [i32; 2]) -> Vec<Tile> {
    let (x, y) = tile_at(center);
    let mut tiles = Vec::with_capacity(9);
    tiles.push((x, y));
    for row in y.saturating_sub(1)..=(y + 1).min(5) {
        for col in x.saturating_sub(1)..=(x + 1).min(5) {
            if (col, row) != (x, y) {
                tiles.push((col, row));
            }
        }
    }
    tiles
}
fn compose(out: &mut [u8], frame: Frame, tiles: &[Image], icons: &[Pixels; 2]) {
    let side = frame.side as usize;
    let [left, top] = frame.center.map(|v| v - frame.side / 2);
    for row in 0..side {
        let y = top + row as i32;
        let mut x = left;
        while x < left + frame.side {
            let count = (TILE - x.rem_euclid(TILE)).min(left + frame.side - x) as usize;
            let at = (row * side + (x - left) as usize) * 4;
            let target = &mut out[at..at + count * 4];
            let key = (x.div_euclid(TILE) as usize, y.div_euclid(TILE) as usize);
            if let Some((_, pixels)) = tiles.iter().find(|(key_at, _)| *key_at == key) {
                let offset =
                    (y.rem_euclid(TILE) as usize * TILE_SIZE + x.rem_euclid(TILE) as usize) * 4;
                target.copy_from_slice(&pixels[offset..offset + count * 4]);
            } else {
                for pixel in target.as_chunks_mut::<4>().0 {
                    *pixel = [31, 26, 21, 255];
                }
            }
            x += count as i32;
        }
    }
    if let Some([x, y]) = frame.pin {
        icon(out, frame.side, &icons[1], [x - left, y - top], 0, [0, 243, 193]);
    }
    icon(out, frame.side, &icons[0], [frame.side / 2; 2], frame.heading, [0xE9, 0xE1, 0x77]);
    let border = [124, 116, 105, 255];
    for (y, row) in out.chunks_exact_mut(side * 4).enumerate() {
        row[..4].copy_from_slice(&border);
        row[(side - 1) * 4..].copy_from_slice(&border);
        if y == 0 || y == side - 1 {
            for pixel in row.as_chunks_mut::<4>().0 {
                *pixel = border;
            }
        }
    }
}
fn icon(out: &mut [u8], side: i32, pixels: &[u8], [x, y]: [i32; 2], heading: i32, color: [u8; 3]) {
    let (sin, cos) = f64::from(heading).to_radians().sin_cos();
    let icon_side = (side * 9 / 100).clamp(20, 34);
    let bound = icon_side * 3 / 4;
    let scale = ICON_SIZE as f64 / f64::from(icon_side);
    for dy in -bound..=bound {
        for dx in -bound..=bound {
            let (px, py) = (x + dx, y + dy);
            if !(0..side).contains(&px) || !(0..side).contains(&py) {
                continue;
            }

            let sx = ((f64::from(dx) * cos + f64::from(dy) * sin) * scale + 64.) as i32;
            let sy = ((f64::from(dy) * cos - f64::from(dx) * sin) * scale + 64.) as i32;
            if !(0..ICON_SIZE as i32).contains(&sx) || !(0..ICON_SIZE as i32).contains(&sy) {
                continue;
            }
            let alpha = u16::from(pixels[(sy as usize * ICON_SIZE + sx as usize) * 4 + 3]);
            let dest = (py as usize * side as usize + px as usize) * 4;
            for (channel, source) in out[dest..dest + 3].iter_mut().zip(color) {
                *channel = ((u16::from(*channel) * (255 - alpha) + u16::from(source) * alpha + 127)
                    / 255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_reserves_player_status_space_and_scales_with_height() {
        let rect = |right, bottom| RECT {
            right,
            bottom,
            ..RECT::default()
        };
        let origin = POINT {
            x: 800,
            y: 150,
        };
        let (side, pos) = layout(rect(2560, 1440), origin).unwrap();
        assert_eq!((side, pos.x - origin.x, pos.y - origin.y), (259, 70, 922));
        let (larger, pos) = layout(rect(3840, 2160), origin).unwrap();
        assert_eq!(larger, 388);
        assert_eq!(pos.y + larger - origin.y, 2160 - 388);
        assert!(layout(rect(640, 400), origin).is_none());
    }

    #[test]
    fn switching_radiation_layers_rejects_a_decode_from_the_old_layer() {
        let mut state = State::default();
        let tile = (2, 3);
        state.wanted.push(tile);
        assert!(state.select_layer(TerrainLayer::Initial));
        state.publish(TerrainLayer::Initial, tile, Arc::from([1u8]));
        assert_eq!(&*state.tiles[0].1, &[1]);
        assert!(state.select_layer(TerrainLayer::Expanded));
        assert!(state.tiles.is_empty());
        state.publish(TerrainLayer::Initial, tile, Arc::from([2u8]));
        assert!(state.tiles.is_empty());
        state.publish(TerrainLayer::Expanded, tile, Arc::from([3u8]));
        assert_eq!(&*state.tiles[0].1, &[3]);
    }

    #[test]
    fn eastward_boundary_maps_to_the_next_column_and_prefetches_it() {
        let before = project([-180001., -38513.]).unwrap();
        let after = project([-180000., -38513.]).unwrap();
        assert_eq!(tile_at(before), (2, 3));
        assert_eq!(tile_at(after), (3, 3));
        assert!(wanted_tiles(before).contains(&(3, 3)));
        assert_eq!(project([f64::NAN, 0.]), None);
        assert_eq!(project([-480001., 0.]), None);
    }

    #[test]
    fn seam_and_pin_use_the_same_pixel_grid() {
        let tiles: Vec<Image> = vec![
            ((2, 3), Arc::from([2, 0, 0, 255].repeat(TILE_SIZE * TILE_SIZE))),
            ((3, 3), Arc::from([3, 0, 0, 255].repeat(TILE_SIZE * TILE_SIZE))),
        ];
        let icons: [Pixels; 2] = [
            Arc::from(vec![0; ICON_SIZE * ICON_SIZE * 4]),
            Arc::from(vec![255; ICON_SIZE * ICON_SIZE * 4]),
        ];
        let side = 224usize;
        let mut out = vec![0; side * side * 4];
        let frame = Frame {
            side: side as i32,
            center: [1536, 1750],
            heading: 0,
            pin: Some([1556, 1750]),
            revision: 0,
        };
        compose(&mut out, frame, &tiles, &icons);
        let pixel = |x| (side / 2 * side + x) * 4;
        assert_eq!(out[pixel(111usize)], 2);
        assert_eq!(out[pixel(112usize)], 3);
        assert_eq!(&out[pixel(132usize)..pixel(132usize) + 4], &[0, 243, 193, 255]);
    }
}
