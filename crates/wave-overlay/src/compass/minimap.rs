//! Minimap backed by a bounded terrain tile worker. The UI only composites completed tiles.
use super::{Result, Sample, Surface, focused, wide};
use starrupture_assets::minimap::{ICON_COUNT, ICON_SIZE, TILE_SIZE, Terrain, Tile, game_paks};
use starrupture_observation_model::compass::{
    FOG_MAP_TILES, FOG_TILE_SIDE, FogMask, MAP_PIVOT, MAP_TILE_WORLD_UNITS,
    MINIMAP_WIDE_TILE_COUNT, QuartzCave, QuartzStatus, TerrainLayer, ZiplineRoute, ZiplineSegment,
    wide_minimap_origin,
};
use std::{
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::*};

mod landmarks;
mod ride_path;
pub(super) mod zoom;
use landmarks::{MARKERS, Marker};
pub(crate) use zoom::CLASS as ZOOM_CONTROL_CLASS;
use zoom::Zoom;

const MIN_SIDE: i32 = 200;
const MIN_MEDIUM_SIDE: i32 = 224;
const TILE: i32 = TILE_SIZE as i32;
const MAX_SIDE: i32 = crate::window::MAX_HUD_COLUMN_WIDTH;
const COMPLETE_FRAME_WAIT: Duration = Duration::from_millis(500);
const TERRAIN_PIXELS_PER_FOG_CELL: i32 = TILE / FOG_TILE_SIDE as i32;
const _: () = assert!(TILE % FOG_TILE_SIDE as i32 == 0);

type Pixels = Arc<[u8]>;
type Image = (Tile, Pixels);

#[derive(Default)]
struct State {
    wanted: Vec<Tile>,
    wanted_window: Option<TerrainWindow>,
    layer: Option<TerrainLayer>,
    tiles: Vec<Image>,
    icons: Option<[Pixels; ICON_COUNT]>,
    revision: u64,
    stopping: bool,
    failed: bool,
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
    cancelled: Arc<AtomicBool>,
}
impl Worker {
    fn new(paks: PathBuf) -> std::io::Result<Self> {
        let shared = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel = cancelled.clone();
        let (worker, path) = (shared.clone(), paks.clone());
        let join = thread::Builder::new().name("minimap-tiles".into()).spawn(move || {
            if let Err(error) = load_tiles(&path, &worker, &cancel)
                && !cancel.load(Ordering::Relaxed)
            {
                if let Ok(mut state) = worker.0.lock() {
                    state.failed = true;
                }
                eprintln!("Minimap unavailable: {error:#}");
            }
        })?;
        Ok(Self {
            paks,
            shared,
            join: Some(join),
            cancelled,
        })
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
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
fn load_tiles(
    paks: &Path,
    shared: &(Mutex<State>, Condvar),
    cancelled: &AtomicBool,
) -> anyhow::Result<()> {
    let mut terrain = Terrain::open_cancellable(paks, || cancelled.load(Ordering::Relaxed))?;
    if cancelled.load(Ordering::Relaxed) {
        return Ok(());
    }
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

#[derive(Clone, PartialEq)]
struct Frame {
    layer: TerrainLayer,
    side: i32,
    alpha: u8,
    center: [i32; 2],
    heading: Option<i32>,
    rotation: i32,
    zoom: Zoom,
    fog_enabled: bool,
    fog: Option<Arc<FogMask>>,
    pin: Option<[i32; 2]>,
    revision: u64,
    markers: [Option<Marker>; 4],
    quartz_caves: Arc<[QuartzCave]>,
    landmark_unlocked: [bool; 4],
    map_height: i32,
    zipline_visible: bool,
    riding_zipline: bool,
    zipline_route: Option<Arc<ZiplineRoute>>,
    show_zipline_routes: bool,
    highlight_ridden_zipline: bool,
    zipline_segments: Arc<[ZiplineSegment]>,
    zipline_highlight: starrupture_observation_model::compass::ZiplineHighlight,
}

impl Frame {
    fn screen_position(&self, pixel: [i32; 2]) -> [f64; 2] {
        let delta = std::array::from_fn(|axis| f64::from(pixel[axis] - self.center[axis]));
        let [x, y] = rotate_offset(delta, -self.rotation);
        let scale = self.zoom.scale();
        [f64::from(self.side / 2) + x * scale, f64::from(self.map_height / 2) + y * scale]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Presentation {
    game: HWND,
    session: u64,
    settings: crate::preferences::MinimapSettings,
    pins: crate::preferences::RecipeSettings,
    placement: crate::window::panel_layout::Placement,
}

#[derive(Default)]
pub(super) struct Panel {
    window: HWND,
    surface: Option<Surface>,
    zoom_controls: Option<zoom::Controls>,
    zoom_controls_attempted: bool,
    backdrop: HWND,
    worker: Option<Worker>,
    last: Option<(Frame, POINT)>,
    confirmed_quartz: Vec<QuartzCave>,
    incomplete_since: Option<Instant>,
    presentation: Option<Presentation>,
    paused: bool,
    resumed_at: Option<Instant>,
    tile: Option<Tile>,
    max_draw_ms: f64,
    zipline_visible: bool,
    status: &'static str,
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
    pub(super) fn diagnostic_visible(&self) -> bool {
        // SAFETY: The panel owns this window on the UI thread.
        !self.window.is_null() && unsafe { IsWindowVisible(self.window) } != 0
    }

    pub(super) fn diagnostic_rendering(&self) -> &'static str {
        match self.worker.as_ref().and_then(|worker| worker.shared.0.try_lock().ok()) {
            Some(state) if state.failed => "Could not load minimap terrain assets",
            _ => "Waiting for a complete minimap frame",
        }
    }

    pub(super) fn status(&self) -> &'static str {
        self.status
    }
    pub(super) fn hide(&self) {
        if let Some(controls) = &self.zoom_controls {
            controls.hide();
        }
        if !self.window.is_null() {
            // SAFETY: The window belongs to this UI-thread panel.
            unsafe { ShowWindow(self.window, SW_HIDE) };
        }
    }
    pub(super) fn menu(
        &mut self,
        game: HWND,
        session: Option<u64>,
        paused: bool,
        settings: crate::preferences::MinimapSettings,
        pins: crate::preferences::RecipeSettings,
        placement: crate::window::panel_layout::Placement,
    ) {
        let presentation = session.filter(|_| !game.is_null()).map(|session| Presentation {
            game,
            session,
            settings,
            pins,
            placement,
        });
        if self.presentation != presentation {
            let world = |presentation: Presentation| (presentation.game, presentation.session);
            if self.presentation.map(world) != presentation.map(world) {
                self.confirmed_quartz.clear();
            }
            self.hide();
            self.last = None;
            self.resumed_at = None;
            self.incomplete_since = None;
            self.presentation = presentation;
        }
        if paused {
            self.hide();
            self.resumed_at = None;
        } else if self.paused && self.last.is_some() {
            // Reuse the complete surface briefly while the first gameplay sample arrives.
            self.resumed_at = Some(Instant::now());
        }
        self.paused = paused;
    }

    pub(super) fn set_backdrop(&mut self, game: HWND, backdrop: HWND) {
        if self.backdrop != backdrop {
            self.backdrop = backdrop;
            self.follow(game);
        }
    }

    pub(super) fn has_backdrop(&self) -> bool {
        !self.backdrop.is_null()
    }

    pub(super) fn follow(&self, game: HWND) {
        let mut visible = false;
        if !self.window.is_null() && self.last.is_some() {
            // SAFETY: Borrow only this panel's retained handle for a visibility query.
            if unsafe { IsWindowVisible(self.window) } != 0 {
                visible = crate::stacking::follow_hud(self.window, game, self.backdrop);
            }
        }
        self.sync_zoom_controls(game, visible);
    }

    fn sync_zoom_controls(&self, game: HWND, visible: bool) {
        if let Some(controls) = &self.zoom_controls {
            if let Some((frame, dest)) =
                self.last.as_ref().filter(|_| visible && self.interactive(game))
            {
                controls.show(game, self.window, frame.side, *dest);
            } else {
                controls.hide();
            }
        }
    }
    fn interactive(&self, game: HWND) -> bool {
        !self.paused && self.backdrop.is_null() && focused(game) && zoom::cursor_visible()
    }

    fn wait_for_complete_frame(&mut self, game: HWND) {
        let since = self.incomplete_since.get_or_insert_with(Instant::now);
        if since.elapsed() <= COMPLETE_FRAME_WAIT {
            self.follow(game);
        } else {
            self.hide();
        }
    }

    pub(super) fn update(
        &mut self,
        game: HWND,
        sample: Option<Sample>,
        executable: &Path,
        settings: crate::preferences::MinimapSettings,
        pins: crate::preferences::RecipeSettings,
        navigation: &starrupture_observation_model::compass::Control,
    ) -> Result<()> {
        if !focused(game) {
            self.follow(game);
            return Ok(());
        }
        let zoom = self.zoom_controls.as_ref().map_or_else(Zoom::default, zoom::Controls::level);
        navigation.set_wide_minimap(zoom.needs_wide_tiles());
        let now = starrupture_wave_core::formatting::now_ms().max(0) as u64;
        let sample = sample.filter(|s| s.valid(now));
        if sample.as_ref().is_some_and(|s| s.menu_open || s.map_unlocked == Some(false)) {
            self.resumed_at = None;
            self.last = None;
            self.hide();
        }
        if sample.as_ref().is_some_and(|s| s.map_unlocked == Some(false)) {
            self.confirmed_quartz.clear();
        }
        let restored = self.try_restore(game, sample.as_ref(), settings, pins);

        self.status = match sample.as_ref() {
            Some(s) if s.map_unlocked == Some(false) => "Waiting for the in-game map unlock.",
            Some(s)
                if s.map_unlocked == Some(true)
                    && s.map_position.is_some()
                    && s.terrain_layer.is_none() =>
            {
                "Minimap terrain is unavailable in this game session."
            }
            Some(s)
                if !settings.hide_fog_of_war && s.map_unlocked == Some(true) && s.fog.is_none() =>
            {
                "Waiting for fog-of-war data."
            }
            _ => "",
        };
        let Some(sample) = sample.filter(|s| !s.menu_open && s.map_unlocked == Some(true)) else {
            navigation.set_quartz_targets(&[]);
            if !restored {
                self.hide();
            }
            return Ok(());
        };
        if !settings.hide_fog_of_war && sample.fog.is_none()
            || matches!(settings.view, crate::preferences::MinimapView::HeadingUp)
                && sample.map_heading.is_none()
        {
            // Keep the last presented surface while fog or heading catches up.
            self.wait_for_complete_frame(game);
            return Ok(());
        }
        if !sample.landmarks_known
            && self.last.as_ref().is_some_and(|(previous, _)| {
                previous
                    .landmark_unlocked
                    .iter()
                    .zip(settings.landmarks)
                    .any(|(&unlocked, show)| unlocked && show)
            })
            && self.incomplete_since.get_or_insert_with(Instant::now).elapsed()
                <= COMPLETE_FRAME_WAIT
        {
            // Expired landmark data can briefly remove and resize a populated legend.
            self.follow(game);
            return Ok(());
        }
        let Some((player, center, layer)) = sample
            .map_position
            .and_then(|player| Some((player, project(player)?, sample.terrain_layer?)))
        else {
            if !restored {
                self.hide();
            }
            return Ok(());
        };
        let mut rect = RECT::default();
        let mut origin = POINT::default();
        // SAFETY: The HWND is borrowed and the initialized output structures live through the queries.
        if unsafe { GetClientRect(game, &mut rect) == 0 || ClientToScreen(game, &mut origin) == 0 }
        {
            self.hide();
            return Ok(());
        }
        let Some((side, dest)) = self.destination(rect, origin, settings, pins) else {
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
            self.confirmed_quartz.clear();
        }
        let Some(worker) = &self.worker else {
            return Ok(());
        };
        let tile = tile_at(center);
        let (state, wake) = &*worker.shared;
        let Ok(mut state) = state.try_lock() else {
            return Ok(());
        };
        if state.failed {
            self.status = "The installed game’s map assets could not be loaded.";
            self.hide();
            return Ok(());
        }
        if state.select_layer(layer) {
            eprintln!("Minimap terrain layer: {layer:?}");
        }
        let tile_window = TerrainWindow::new(center, zoom);
        if state.wanted_window != Some(tile_window) || state.wanted.first() != Some(&tile) {
            state.wanted = tile_window.wanted(tile);
            state.wanted_window = Some(tile_window);
        }
        if missing(&state).is_some() {
            wake.notify_one();
        }
        let Some(icons) = state.icons.clone() else {
            return Ok(());
        };
        let unlocked =
            std::array::from_fn(|i| sample.landmark_unlocked[i] && settings.landmarks[i]);
        let points =
            std::array::from_fn(|index| sample.landmarks[index].filter(|_| unlocked[index]));
        self.zipline_visible =
            landmarks::show_zipline(self.zipline_visible, player, points[2], sample.riding_zipline);
        let map_height = side - landmarks::legend_height(side, unlocked);
        let heading = sample.map_heading.map(|heading| heading.round() as i32 % 360);
        let rotation = match settings.view {
            crate::preferences::MinimapView::NorthUp => 0,
            crate::preferences::MinimapView::HeadingUp => heading.unwrap_or_default(),
        };
        let show_zipline_routes = sample.landmark_unlocked[2] && settings.zipline_routes_visible();
        let highlight_ridden_zipline =
            sample.landmark_unlocked[2] && settings.ridden_zipline_highlight();
        let any_zipline_lines = show_zipline_routes || highlight_ridden_zipline;
        let mut frame = Frame {
            layer,
            side,
            alpha: settings.alpha(),
            map_height,
            landmark_unlocked: unlocked,
            zipline_visible: self.zipline_visible,
            riding_zipline: sample.riding_zipline,
            zipline_route: sample.zipline_route.filter(|_| any_zipline_lines),
            show_zipline_routes,
            highlight_ridden_zipline,
            zipline_highlight: sample.zipline_highlight,
            zipline_segments: if any_zipline_lines {
                sample.zipline_segments
            } else {
                Arc::default()
            },
            center,
            heading,
            rotation,
            zoom,
            fog_enabled: !settings.hide_fog_of_war,
            fog: sample.fog.filter(|_| !settings.hide_fog_of_war),
            pin: sample.pin.and_then(|p| project(p.position)),
            revision: state.revision,
            markers: landmarks::place([side, map_height], player, points, rotation, zoom),
            quartz_caves: if settings.underground_caves {
                sample.quartz_caves.clone()
            } else {
                Arc::default()
            },
        };
        if settings.underground_caves {
            retain_confirmed_quartz(&mut frame, &mut self.confirmed_quartz);
        } else {
            self.confirmed_quartz.clear();
        }
        navigation.set_quartz_targets(&visible_quartz_targets(&frame, player));
        if !viewport_ready(&frame, &state.tiles) {
            drop(state);
            self.wait_for_complete_frame(game);
            return Ok(());
        }
        self.resumed_at = None;
        self.incomplete_since = None;
        let tiles = state.tiles.clone();
        drop(state);
        if self
            .last
            .as_ref()
            .is_none_or(|(previous, pos)| *previous != frame || pos.x != dest.x || pos.y != dest.y)
        {
            if !focused(game) {
                self.follow(game);
                return Ok(());
            }
            let started = Instant::now();
            self.draw(&frame, &tiles, &icons, dest)?;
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
        if self.interactive(game) && !self.zoom_controls_attempted {
            self.zoom_controls_attempted = true;
            match zoom::Controls::new() {
                Ok(controls) => self.zoom_controls = Some(controls),
                Err(error) => eprintln!("Minimap zoom controls unavailable: {error:#}"),
            }
        }
        if focused(game) {
            let visible = crate::stacking::follow_hud(self.window, game, self.backdrop);
            self.sync_zoom_controls(game, visible);
        } else {
            self.follow(game);
        }
        Ok(())
    }

    fn try_restore(
        &mut self,
        game: HWND,
        sample: Option<&Sample>,
        settings: crate::preferences::MinimapSettings,
        pins: crate::preferences::RecipeSettings,
    ) -> bool {
        let Some(resumed_at) = self.resumed_at else {
            return false;
        };
        let Some((frame, position)) = self.last.as_ref() else {
            return false;
        };
        if resumed_at.elapsed() > COMPLETE_FRAME_WAIT {
            self.hide();
            return false;
        }
        if sample.and_then(|s| s.terrain_layer).is_some_and(|layer| layer != frame.layer) {
            self.resumed_at = None;
            self.hide();
            return false;
        }
        let mut rect = RECT::default();
        let mut origin = POINT::default();
        // SAFETY: These queries borrow the game HWND and write only to initialized local values.
        if unsafe { GetClientRect(game, &mut rect) == 0 || ClientToScreen(game, &mut origin) == 0 }
        {
            return false;
        }
        let fits = self.destination(rect, origin, settings, pins).is_some_and(|(side, dest)| {
            frame.side == side && dest.x == position.x && dest.y == position.y
        });
        if !fits {
            self.resumed_at = None;
            self.hide();
            return false;
        }
        focused(game) && crate::stacking::follow_hud(self.window, game, self.backdrop)
    }

    fn destination(
        &self,
        rect: RECT,
        origin: POINT,
        settings: crate::preferences::MinimapSettings,
        pins: crate::preferences::RecipeSettings,
    ) -> Option<(i32, POINT)> {
        let client = [rect.right, rect.bottom];
        let placement = self.presentation.map_or_else(Default::default, |p| p.placement);
        let column = crate::recipe_tracker::left_column_width(
            client,
            placement.recipe_settings(pins),
            false,
        );
        let (side, default) = layout(rect, POINT::default(), settings.size.percent(), column)?;
        let offset = placement
            .position
            .unwrap_or_else(|| placement.automatic_origin([default.x, default.y], side, client[0]));
        let [x, y] = crate::window::panel_layout::clamp(offset, [side; 2], client);
        Some((
            side,
            POINT {
                x: origin.x + x,
                y: origin.y + y,
            },
        ))
    }

    fn draw(
        &mut self,
        frame: &Frame,
        tiles: &[Image],
        icons: &[Pixels; ICON_COUNT],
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
            self.surface = Some(Surface::with_font_height(
                frame.side,
                frame.side,
                landmarks::legend_font_height(frame.side),
            )?);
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
            SourceConstantAlpha: frame.alpha,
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
            landmarks::draw_labels(surface, frame);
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

pub(crate) fn layout(
    rect: RECT,
    origin: POINT,
    scale: i32,
    column_width: Option<i32>,
) -> Option<(i32, POINT)> {
    if rect.right < MIN_MEDIUM_SIDE * 2 || rect.bottom < MIN_MEDIUM_SIDE * 2 {
        return None;
    }
    let medium = (rect.bottom * 18 / 100).max(MIN_MEDIUM_SIDE);
    let side = column_width.unwrap_or_else(|| (medium * scale / 100).clamp(MIN_SIDE, MAX_SIDE));
    // Leave room above the health bar for the game's status effects.
    let left_inset = crate::window::hud_edge_inset(rect.right);
    let status_reserve = rect.bottom * 215 / 1000;
    Some((
        side,
        POINT {
            x: origin.x + left_inset,
            y: origin.y + rect.bottom - status_reserve - side,
        },
    ))
}

fn project(world: [f64; 2]) -> Option<[i32; 2]> {
    let pixel = map_pixel(world)?;
    pixel.iter().all(|v| (0..TILE * 6).contains(v)).then_some(pixel)
}

fn map_pixel(world: [f64; 2]) -> Option<[i32; 2]> {
    world.iter().all(|v| v.is_finite() && v.abs() < 1e7).then(|| {
        std::array::from_fn(|i| {
            ((world[i] - MAP_PIVOT[i]) * f64::from(TILE) / MAP_TILE_WORLD_UNITS).floor() as i32
        })
    })
}
fn tile_at([x, y]: [i32; 2]) -> Tile {
    ((x / TILE) as usize, (y / TILE) as usize)
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct TerrainWindow {
    origin: [i32; 2],
    side: usize,
}

impl TerrainWindow {
    fn new(center: [i32; 2], zoom: Zoom) -> Self {
        if zoom.needs_wide_tiles() {
            let local = center.map(|pixel| f64::from(pixel) / f64::from(TILE));
            Self {
                origin: wide_minimap_origin(local).map(|tile| tile as i32),
                side: MINIMAP_WIDE_TILE_COUNT,
            }
        } else {
            Self {
                origin: center.map(|pixel| pixel / TILE - 1),
                side: 3,
            }
        }
    }

    fn tile(self, col: usize, row: usize) -> Option<Tile> {
        let x = self.origin[0] + col as i32;
        let y = self.origin[1] + row as i32;
        let bounds = 0..FOG_MAP_TILES as i32;
        (bounds.contains(&x) && bounds.contains(&y)).then_some((x as usize, y as usize))
    }

    fn wanted(self, center: Tile) -> Vec<Tile> {
        let mut tiles = Vec::with_capacity(self.side * self.side);
        tiles.push(center);
        for row in 0..self.side {
            for col in 0..self.side {
                if let Some(tile) = self.tile(col, row).filter(|&tile| tile != center) {
                    tiles.push(tile);
                }
            }
        }
        tiles
    }
}
fn viewport_tiles(
    center: [i32; 2],
    side: i32,
    height: i32,
    rotation: i32,
    zoom: Zoom,
) -> impl Iterator<Item = Tile> {
    let [cos, sin] = rotate_offset([1.0, 0.0], rotation).map(f64::abs);
    let half_width = f64::from(side / 2) / zoom.scale();
    let half_height = f64::from(height / 2) / zoom.scale();
    let extents = [
        (cos * half_width + sin * half_height).ceil() as i32,
        (sin * half_width + cos * half_height).ceil() as i32,
    ];
    let tile_limit = FOG_MAP_TILES as i32 - 1;
    let [x, y] = std::array::from_fn(|i| {
        let lo = (center[i] - extents[i]).div_euclid(TILE).max(0) as usize;
        let hi = (center[i] + extents[i]).div_euclid(TILE).min(tile_limit) as usize;
        lo..=hi
    });
    y.flat_map(move |row| x.clone().map(move |col| (col, row)))
}

fn viewport_ready(frame: &Frame, tiles: &[Image]) -> bool {
    viewport_tiles(frame.center, frame.side, frame.map_height, frame.rotation, frame.zoom).all(
        |tile| {
            tiles.iter().any(|(loaded, _)| *loaded == tile)
                && (!frame.fog_enabled
                    || frame
                        .fog
                        .as_ref()
                        .is_some_and(|mask| mask.tiles().any(|[x, y]| (x, y) == tile)))
        },
    )
}

fn compose(out: &mut [u8], frame: &Frame, tiles: &[Image], icons: &[Pixels; ICON_COUNT]) {
    let side = frame.side as usize;
    let height = frame.map_height as usize;
    let (out, footer) = out.split_at_mut(side * height * 4);
    if frame.rotation == 0 && frame.zoom == Zoom::Normal {
        paint_north_up(out, frame, tiles);
    } else {
        paint_heading_up(out, frame, tiles);
    }
    ride_path::paint(
        out,
        frame,
        frame.riding_zipline.then_some(frame.zipline_route.as_deref()).flatten(),
    );
    let player = [frame.side / 2, frame.map_height / 2];
    if let Some(pin) = frame.pin {
        let position = frame.screen_position(pin).map(|value| value.round() as i32);
        icon(out, frame.side, &icons[1], position, 0, [0, 243, 193]);
    }
    if let Some(texture) = icons
        .get(starrupture_assets::minimap::QUARTZ_CAVE_ICON)
        .filter(|pixels| pixels.len() == ICON_SIZE * ICON_SIZE * 4)
    {
        for cave in frame.quartz_caves.iter() {
            // The entrance determines visibility for the entire symbol.
            let Some(pixel) = map_pixel(cave.entrance).filter(|&pixel| revealed(frame, pixel))
            else {
                continue;
            };
            if let Some(position) = cave_position(frame, pixel) {
                paint_quartz_cave(
                    out,
                    frame.side,
                    position,
                    texture,
                    icon_size(frame.side),
                    cave.status == QuartzStatus::Depleted,
                );
            }
        }
    }
    for (index, marker) in frame.markers.iter().enumerate() {
        if let Some(marker) = marker
            && (index != 2 || frame.zipline_visible)
        {
            marker.paint(out, frame.side, &icons[index + 2], MARKERS[index].1);
        }
    }
    if let Some(heading) = frame.heading {
        icon(out, frame.side, &icons[0], player, heading - frame.rotation, [0xE9, 0xE1, 0x77]);
    }
    let border = crate::window::HUD_BORDER_BGRA;
    let legend_divider = [124, 116, 105, 255];
    for (y, row) in out.chunks_exact_mut(side * 4).enumerate() {
        row[..4].copy_from_slice(&border);
        row[(side - 1) * 4..].copy_from_slice(&border);
        if y == 0 || (y == height - 1 && footer.is_empty()) {
            row.as_chunks_mut::<4>().0.fill(border);
        } else if y == height - 1 {
            row[4..(side - 1) * 4].as_chunks_mut::<4>().0.fill(legend_divider);
        }
    }
    landmarks::paint_footer(footer, frame, icons, border);
}

fn retain_confirmed_quartz(frame: &mut Frame, confirmed: &mut Vec<QuartzCave>) {
    if frame.quartz_caves.is_empty() && confirmed.is_empty() {
        return;
    }
    let in_view = |cave: &QuartzCave| {
        map_pixel(cave.entrance).and_then(|pixel| cave_position(frame, pixel)).is_some()
    };
    confirmed.retain(in_view);
    let mut visible = Vec::new();
    for cave in frame.quartz_caves.iter().filter(|cave| in_view(cave)) {
        let remembered = confirmed.iter_mut().find(|old| old.entrance == cave.entrance);
        if let Some(remembered) = remembered {
            if cave.status != QuartzStatus::Unknown {
                *remembered = *cave;
            }
            visible.push(*remembered);
        } else {
            if cave.status != QuartzStatus::Unknown {
                confirmed.push(*cave);
            }
            visible.push(*cave);
        }
    }
    for cave in confirmed.iter() {
        if !visible.iter().any(|other| other.entrance == cave.entrance) {
            visible.push(*cave);
        }
    }
    frame.quartz_caves = visible.into();
}

fn visible_quartz_targets(frame: &Frame, player: [f64; 2]) -> Vec<[f64; 2]> {
    let mut entrances: Vec<_> = frame
        .quartz_caves
        .iter()
        .filter(|cave| {
            cave.status == QuartzStatus::Unknown
                && map_pixel(cave.entrance).is_some_and(|pixel| {
                    revealed(frame, pixel) && cave_position(frame, pixel).is_some()
                })
        })
        .map(|cave| cave.entrance)
        .collect();
    let distance = |point: [f64; 2]| (point[0] - player[0]).hypot(point[1] - player[1]);
    entrances.sort_by(|&a, &b| distance(a).total_cmp(&distance(b)));
    entrances
}

fn cave_position(frame: &Frame, pixel: [i32; 2]) -> Option<[i32; 2]> {
    let [x, y] = frame.screen_position(pixel);
    (x >= 0. && x < f64::from(frame.side) && y >= 0. && y < f64::from(frame.map_height))
        .then(|| [x.round() as i32, y.round() as i32])
}

const MISSING_TERRAIN: [u8; 4] = [31, 26, 21, 255];
const FOGGED_TERRAIN: [u8; 4] = [0, 0, 0, 255];

fn revealed(frame: &Frame, world_pixel: [i32; 2]) -> bool {
    !frame.fog_enabled
        || frame.fog.as_ref().is_some_and(|fog| {
            fog.revealed(world_pixel.map(|v| v.div_euclid(TERRAIN_PIXELS_PER_FOG_CELL)))
        })
}

fn rotate_offset([x, y]: [f64; 2], degrees: i32) -> [f64; 2] {
    let (sin, cos) = f64::from(degrees).to_radians().sin_cos();
    [x * cos - y * sin, x * sin + y * cos]
}

fn paint_heading_up(out: &mut [u8], frame: &Frame, tiles: &[Image]) {
    let window = TerrainWindow::new(frame.center, frame.zoom);
    let origin = window.origin;
    let neighbourhood: [[Option<&[u8]>; MINIMAP_WIDE_TILE_COUNT]; MINIMAP_WIDE_TILE_COUNT] =
        std::array::from_fn(|row| {
            std::array::from_fn(|col| {
                if row >= window.side || col >= window.side {
                    return None;
                }
                let key = window.tile(col, row)?;
                tiles.iter().find(|(tile, _)| *tile == key).map(|(_, pixels)| pixels.as_ref())
            })
        });
    const SHIFT: i32 = 16;
    const ONE: i32 = 1 << SHIFT;
    let fixed = |value: f64| (value * f64::from(ONE)).round() as i32;
    let [cos, sin] = rotate_offset([1. / frame.zoom.scale(), 0.], frame.rotation).map(fixed);
    let [x, y] =
        std::array::from_fn(|axis| (frame.center[axis] - origin[axis] * TILE) * ONE + ONE / 2);
    let half_width = frame.side / 2;
    let half_height = frame.map_height / 2;
    let stride = frame.side as usize * 4;
    for (row, target) in out.chunks_exact_mut(stride).enumerate() {
        let dy = row as i32 - half_height;
        let mut src_x = x - half_width * cos - dy * sin;
        let mut src_y = y - half_width * sin + dy * cos;
        for pixel in target.as_chunks_mut::<4>().0 {
            let ix = src_x >> SHIFT;
            let iy = src_y >> SHIFT;
            let tile_x = ix.div_euclid(TILE) as usize;
            let tile_y = iy.div_euclid(TILE) as usize;
            if !revealed(frame, [origin[0] * TILE + ix, origin[1] * TILE + iy]) {
                *pixel = FOGGED_TERRAIN;
            } else if let Some(tile) =
                neighbourhood.get(tile_y).and_then(|row| row.get(tile_x)).copied().flatten()
            {
                let offset =
                    (iy.rem_euclid(TILE) as usize * TILE_SIZE + ix.rem_euclid(TILE) as usize) * 4;
                pixel.copy_from_slice(&tile[offset..offset + 4]);
            } else {
                *pixel = MISSING_TERRAIN;
            }
            src_x += cos;
            src_y += sin;
        }
    }
}

fn paint_north_up(out: &mut [u8], frame: &Frame, tiles: &[Image]) {
    let side = frame.side as usize;
    let height = frame.map_height as usize;
    let [left, top] = [frame.center[0] - frame.side / 2, frame.center[1] - frame.map_height / 2];
    for row in 0..height {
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
                    *pixel = MISSING_TERRAIN;
                }
            }
            if frame.fog_enabled {
                let mut world_x = x;
                let mut pixels = target.as_chunks_mut::<4>().0;
                while !pixels.is_empty() {
                    let cell = TERRAIN_PIXELS_PER_FOG_CELL
                        - world_x.rem_euclid(TERRAIN_PIXELS_PER_FOG_CELL);
                    let (span, remaining) = pixels.split_at_mut((cell as usize).min(pixels.len()));
                    if !revealed(frame, [world_x, y]) {
                        span.fill(FOGGED_TERRAIN);
                    }
                    world_x += span.len() as i32;
                    pixels = remaining;
                }
            }
            x += count as i32;
        }
    }
}
fn icon(out: &mut [u8], side: i32, pixels: &[u8], [x, y]: [i32; 2], heading: i32, color: [u8; 3]) {
    paint_icon(out, side, [x, y], pixels, heading, color, (icon_size(side), 255));
}
fn icon_size(side: i32) -> i32 {
    (side * 9 / 100).clamp(20, 34)
}

pub(crate) fn paint_quartz_cave(
    out: &mut [u8],
    width: i32,
    position: [i32; 2],
    texture: &[u8],
    size: i32,
    depleted: bool,
) {
    paint_icon(
        out,
        width,
        position,
        texture,
        0,
        [255; 3],
        (
            size,
            if depleted {
                105
            } else {
                255
            },
        ),
    );
}

fn paint_icon(
    out: &mut [u8],
    stride: i32,
    [x, y]: [i32; 2],
    pixels: &[u8],
    heading: i32,
    color: [u8; 3],
    (icon_side, opacity): (i32, u8),
) {
    let height = (out.len() / (stride as usize * 4)) as i32;
    let (sin, cos) = f64::from(heading).to_radians().sin_cos();
    let bound = icon_side * 3 / 4;
    let scale = ICON_SIZE as f64 / f64::from(icon_side);
    for dy in -bound..=bound {
        for dx in -bound..=bound {
            let (px, py) = (x + dx, y + dy);
            if !(0..stride).contains(&px) || !(0..height).contains(&py) {
                continue;
            }

            let sx = ((f64::from(dx) * cos + f64::from(dy) * sin) * scale + 64.) as i32;
            let sy = ((f64::from(dy) * cos - f64::from(dx) * sin) * scale + 64.) as i32;
            if !(0..ICON_SIZE as i32).contains(&sx) || !(0..ICON_SIZE as i32).contains(&sy) {
                continue;
            }
            let source_alpha = u16::from(pixels[(sy as usize * ICON_SIZE + sx as usize) * 4 + 3]);
            let alpha = (source_alpha * u16::from(opacity) + 127) / 255;
            let dest = (py as usize * stride as usize + px as usize) * 4;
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
    fn pause_restore_requires_the_same_world_and_presentation() {
        let game = 1usize as HWND;
        let settings = crate::preferences::MinimapSettings::default();
        let pins = crate::preferences::RecipeSettings::default();
        let frame = Frame {
            layer: TerrainLayer::Initial,
            side: 224,
            alpha: 255,
            zoom: Zoom::Normal,
            center: [0, 0],
            heading: Some(0),
            rotation: 0,
            fog_enabled: false,
            fog: None,
            pin: None,
            revision: 0,
            markers: [None; 4],
            quartz_caves: Default::default(),
            landmark_unlocked: [false; 4],
            map_height: 224,
            zipline_visible: false,
            riding_zipline: false,
            zipline_route: None,
            show_zipline_routes: true,
            highlight_ridden_zipline: true,
            zipline_segments: Default::default(),
            zipline_highlight: Default::default(),
        };
        let mut panel = Panel::default();
        panel.menu(game, Some(1), false, settings, pins, Default::default());
        panel.last = Some((frame.clone(), POINT::default()));
        panel.menu(game, Some(1), true, settings, pins, Default::default());
        assert!(panel.last.is_some());
        assert!(panel.resumed_at.is_none());
        panel.menu(game, Some(1), false, settings, pins, Default::default());
        let first_resume = panel.resumed_at.unwrap();
        panel.menu(game, Some(1), false, settings, pins, Default::default());
        assert_eq!(panel.resumed_at, Some(first_resume));

        panel.menu(game, Some(1), true, settings, pins, Default::default());
        panel.menu(game, Some(2), false, settings, pins, Default::default());
        assert!(panel.last.is_none());
        assert!(panel.resumed_at.is_none());

        panel.last = Some((frame.clone(), POINT::default()));
        panel.menu(game, Some(2), true, settings, pins, Default::default());
        let changed = crate::preferences::MinimapSettings {
            transparency: 50,
            ..settings
        };
        panel.menu(game, Some(2), false, changed, pins, Default::default());
        assert!(panel.last.is_none());
        assert!(panel.resumed_at.is_none());

        panel.last = Some((frame, POINT::default()));
        panel.menu(game, Some(2), true, changed, pins, Default::default());
        panel.menu(
            game,
            Some(2),
            false,
            changed,
            pins,
            crate::window::panel_layout::Placement {
                position: Some([500, 600]),
                ..Default::default()
            },
        );
        assert!(panel.last.is_none());
        assert!(panel.resumed_at.is_none());
    }

    #[test]
    fn custom_minimap_position_clamps_to_the_client_and_survives_resume() {
        let game = 1usize as HWND;
        let settings = crate::preferences::MinimapSettings::default();
        let pins = crate::preferences::RecipeSettings::default();
        let rect = RECT {
            right: 1920,
            bottom: 1080,
            ..Default::default()
        };
        let origin = POINT {
            x: -1920,
            y: 200,
        };
        let mut panel = Panel::default();
        panel.menu(
            game,
            Some(1),
            false,
            settings,
            pins,
            crate::window::panel_layout::Placement {
                position: Some([1900, 1060]),
                ..Default::default()
            },
        );
        let (side, point) = panel.destination(rect, origin, settings, pins).unwrap();
        assert_eq!([point.x, point.y], [-side, 1280 - side]);
        panel.menu(
            game,
            Some(1),
            true,
            settings,
            pins,
            crate::window::panel_layout::Placement {
                position: Some([1900, 1060]),
                ..Default::default()
            },
        );
        panel.menu(
            game,
            Some(1),
            false,
            settings,
            pins,
            crate::window::panel_layout::Placement {
                position: Some([1900, 1060]),
                ..Default::default()
            },
        );
        let (_, resumed) = panel.destination(rect, origin, settings, pins).unwrap();
        assert_eq!([resumed.x, resumed.y], [point.x, point.y]);
        panel.menu(game, Some(1), false, settings, pins, Default::default());
        let (_, reset) = panel.destination(rect, origin, settings, pins).unwrap();
        assert_ne!([reset.x, reset.y], [point.x, point.y]);
        assert!(panel.last.is_none());
    }

    #[test]
    fn layout_aligns_with_the_left_hud_and_clears_player_status() {
        let rect = |right, bottom| RECT {
            right,
            bottom,
            ..RECT::default()
        };
        let origin = POINT {
            x: 800,
            y: 150,
        };
        let (side, pos) = layout(rect(2560, 1440), origin, 100, None).unwrap();
        assert_eq!((side, pos.x - origin.x, pos.y - origin.y), (259, 8, 872));
        let pins = crate::preferences::RecipeSettings {
            position: crate::preferences::RecipeSettings::LEFT_POSITION,
            ..Default::default()
        };
        let width = crate::recipe_tracker::left_column_width([2560, 1440], pins, false).unwrap();
        let (side, pos) = layout(rect(2560, 1440), origin, 85, Some(width)).unwrap();
        assert_eq!((side, pos.x - origin.x, pos.y + side - origin.y), (300, 8, 1131));
        let (larger, pos) = layout(rect(3840, 2160), origin, 100, None).unwrap();
        assert_eq!(larger, 388);
        assert_eq!(pos.x - origin.x, 12);
        assert_eq!(pos.y + larger - origin.y, 2160 - 464);
        assert!(layout(rect(640, 400), origin, 100, None).is_none());
        assert_eq!(
            [85, 100, 120].map(|scale| layout(rect(1920, 1080), origin, scale, None).unwrap().0),
            [200, 224, 268]
        );
    }

    #[test]
    fn viewport_gate_waits_for_neighbours_and_allows_the_map_edge() {
        assert_eq!(
            viewport_tiles([16, 16], 286, 200, 45, Zoom::Normal).collect::<Vec<_>>(),
            vec![(0, 0)]
        );
        assert_eq!(
            viewport_tiles([TILE - 10, TILE - 10], 286, 200, 45, Zoom::Normal).collect::<Vec<_>>(),
            vec![(0, 0), (1, 0), (0, 1), (1, 1)],
        );
    }

    #[test]
    fn widest_rotated_view_uses_only_prefetched_terrain_and_fog_tiles() {
        for center in [[0, 0], [TILE - 1; 2], [TILE * 3; 2], [TILE * 3 + 480; 2], [TILE * 6 - 1; 2]]
        {
            let world = std::array::from_fn(|axis| {
                MAP_PIVOT[axis]
                    + (f64::from(center[axis]) + 0.5) * MAP_TILE_WORLD_UNITS / f64::from(TILE)
            });
            for zoom in Zoom::LEVELS {
                let loaded = TerrainWindow::new(center, zoom).wanted(tile_at(center));
                let fog = FogMask::for_minimap(world, zoom.needs_wide_tiles()).unwrap();
                for heading in 0..360 {
                    assert!(
                        viewport_tiles(center, MAX_SIDE, MAX_SIDE, heading, zoom)
                            .all(|tile| loaded.contains(&tile)
                                && fog.tiles().any(|[x, y]| tile == (x, y)))
                    );
                }
            }
        }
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
        assert!(TerrainWindow::new(before, Zoom::Normal).wanted(tile_at(before)).contains(&(3, 3)));
        assert_eq!(project([f64::NAN, 0.]), None);
        assert_eq!(project([-480001., 0.]), None);
    }

    #[test]
    fn hidden_zipline_icon_still_appears_in_the_legend() {
        let side = 224;
        let unlocked = [false, false, true, false];
        let map_height = side - landmarks::legend_height(side, unlocked);
        let player = [0., 0.];
        let markers = landmarks::place(
            [side, map_height],
            player,
            [None, None, Some(player), None],
            0,
            Zoom::Normal,
        );
        let icons: [Pixels; ICON_COUNT] = std::array::from_fn(|index| {
            Arc::from(vec![
                if index == 4 {
                    255
                } else {
                    0
                };
                ICON_SIZE * ICON_SIZE * 4
            ])
        });
        let mut out = vec![0; (side * side * 4) as usize];
        for riding_zipline in [false, true] {
            let frame = Frame {
                layer: TerrainLayer::Initial,
                side,
                alpha: 255,
                zoom: Zoom::Normal,
                center: project(player).unwrap(),
                heading: Some(0),
                rotation: 0,
                pin: None,
                revision: 0,
                markers,
                quartz_caves: Default::default(),
                landmark_unlocked: unlocked,
                map_height,
                zipline_visible: false,
                riding_zipline,
                zipline_route: None,
                show_zipline_routes: true,
                highlight_ridden_zipline: true,
                zipline_segments: Default::default(),
                zipline_highlight: Default::default(),
                fog_enabled: false,
                fog: None,
            };
            compose(&mut out, &frame, &[], &icons);
            let pixel = |x, y| &out[((y * side + x) * 4) as usize..][..4];
            assert_eq!(pixel(side / 2, map_height / 2), &[31, 26, 21, 255]);
            let border = crate::window::HUD_BORDER_BGRA;
            assert_eq!(pixel(side / 2, 0), &border);
            assert_ne!(pixel(side / 2, 1), &border);
            assert_eq!(pixel(0, map_height), &border);
            assert_ne!(pixel(1, map_height), &border);
            assert_ne!(pixel(side / 2, map_height - 1), &border);
            assert_eq!(pixel(side / 2, side - 1), &border);
            let [icon_x, icon_y] = landmarks::legend_icon_center(side);
            assert_eq!(pixel(icon_x, map_height + icon_y), &[104, 205, 255, 255]);
        }
    }

    #[test]
    fn quartz_caves_are_clipped_rotated_and_faded_inside_the_terrain() {
        let side = 224;
        let map_height = 180;
        let entrance = [0., 0.];
        let center = map_pixel(entrance).unwrap();
        let icons: [Pixels; ICON_COUNT] = std::array::from_fn(|index| {
            if index == starrupture_assets::minimap::QUARTZ_CAVE_ICON {
                Arc::from(vec![255; ICON_SIZE * ICON_SIZE * 4])
            } else {
                Arc::from([])
            }
        });
        let mut frame = Frame {
            layer: TerrainLayer::Initial,
            side,
            alpha: 255,
            zoom: Zoom::Normal,
            center,
            heading: None,
            rotation: 0,
            pin: None,
            revision: 0,
            markers: [None; 4],
            quartz_caves: Arc::from([QuartzCave {
                entrance,
                status: QuartzStatus::Remaining,
            }]),
            landmark_unlocked: [false; 4],
            map_height,
            zipline_visible: false,
            riding_zipline: false,
            zipline_route: None,
            show_zipline_routes: true,
            highlight_ridden_zipline: true,
            zipline_segments: Default::default(),
            zipline_highlight: Default::default(),
            fog_enabled: false,
            fog: None,
        };
        let mut out = vec![0; (side * side * 4) as usize];
        let center_byte = ((map_height / 2 * side + side / 2) * 4) as usize;
        compose(&mut out, &frame, &[], &icons);
        assert_eq!(&out[center_byte..][..4], &[255; 4]);
        frame.quartz_caves = Arc::from([QuartzCave {
            entrance,
            status: QuartzStatus::Depleted,
        }]);
        compose(&mut out, &frame, &[], &icons);
        assert!(out[center_byte] > MISSING_TERRAIN[0] && out[center_byte] < 255);
        frame.quartz_caves = Arc::from([QuartzCave {
            entrance,
            status: QuartzStatus::Unknown,
        }]);
        compose(&mut out, &frame, &[], &icons);
        assert_eq!(&out[center_byte..][..4], &[255; 4]);
        frame.fog_enabled = true;
        compose(&mut out, &frame, &[], &icons);
        assert_eq!(&out[center_byte..][..4], &FOGGED_TERRAIN);
        assert_eq!(cave_position(&frame, [center[0] + 100, center[1]]), Some([212, 90]));
        frame.rotation = 90;
        assert_eq!(cave_position(&frame, [center[0] + 100, center[1]]), None);
        assert_eq!(cave_position(&frame, [center[0] - 90, center[1]]), None);
        assert_eq!(cave_position(&frame, [center[0] + 80, center[1]]), Some([112, 10]));

        let mut confirmed = Vec::new();
        let report = |status| {
            Arc::from([QuartzCave {
                entrance,
                status,
            }])
        };
        frame.quartz_caves = report(QuartzStatus::Remaining);
        retain_confirmed_quartz(&mut frame, &mut confirmed);
        frame.quartz_caves = report(QuartzStatus::Unknown);
        retain_confirmed_quartz(&mut frame, &mut confirmed);
        assert_eq!(frame.quartz_caves[0].status, QuartzStatus::Remaining);
        frame.quartz_caves = report(QuartzStatus::Depleted);
        retain_confirmed_quartz(&mut frame, &mut confirmed);
        frame.quartz_caves = Default::default();
        retain_confirmed_quartz(&mut frame, &mut confirmed);
        assert_eq!(frame.quartz_caves[0].status, QuartzStatus::Depleted);
        frame.center[0] += 250;
        retain_confirmed_quartz(&mut frame, &mut confirmed);
        assert!(frame.quartz_caves.is_empty() && confirmed.is_empty());
        frame.center = center;
        frame.quartz_caves = report(QuartzStatus::Unknown);
        retain_confirmed_quartz(&mut frame, &mut confirmed);
        assert_eq!(frame.quartz_caves[0].status, QuartzStatus::Unknown);
        let near = [0., 1000.];
        let far = [0., 3000.];
        let known = [0., 5000.];
        let outside = [0., 65_000.];
        frame.fog_enabled = false;
        frame.quartz_caves = Arc::from([
            QuartzCave {
                entrance: outside,
                status: QuartzStatus::Unknown,
            },
            QuartzCave {
                entrance: far,
                status: QuartzStatus::Unknown,
            },
            QuartzCave {
                entrance: known,
                status: QuartzStatus::Depleted,
            },
            QuartzCave {
                entrance: near,
                status: QuartzStatus::Unknown,
            },
        ]);
        assert_eq!(visible_quartz_targets(&frame, entrance), vec![near, far]);

        let first_revealed_x = center[0].div_euclid(TERRAIN_PIXELS_PER_FOG_CELL);
        let tile = tile_at(center);
        let mut fog = FogMask::new(entrance).unwrap();
        let cells: Vec<_> = (0..FOG_TILE_SIDE * FOG_TILE_SIDE)
            .map(|index| {
                let x = tile.0 * FOG_TILE_SIDE + index % FOG_TILE_SIDE;
                if x as i32 >= first_revealed_x {
                    255
                } else {
                    0
                }
            })
            .collect();
        assert!(fog.set_tile([tile.0, tile.1], &cells));
        frame.fog_enabled = true;
        frame.fog = Some(Arc::new(fog));

        let hidden_pixel = [first_revealed_x * TERRAIN_PIXELS_PER_FOG_CELL - 1, center[1]];
        let hidden_entrance = std::array::from_fn(|axis| {
            MAP_PIVOT[axis]
                + (f64::from(hidden_pixel[axis]) + 0.5) * MAP_TILE_WORLD_UNITS / f64::from(TILE)
        });
        let mut terrain = out.clone();
        for rotation in [0, 37, 90] {
            frame.rotation = rotation;
            frame.quartz_caves = Default::default();
            compose(&mut terrain, &frame, &[], &icons);
            for status in [QuartzStatus::Unknown, QuartzStatus::Remaining, QuartzStatus::Depleted] {
                frame.quartz_caves = Arc::from([QuartzCave {
                    entrance: hidden_entrance,
                    status,
                }]);
                compose(&mut out, &frame, &[], &icons);
                assert_eq!(out, terrain, "hidden entrance at rotation {rotation}");
                frame.quartz_caves = Arc::from([QuartzCave {
                    entrance,
                    status,
                }]);
                compose(&mut out, &frame, &[], &icons);
                let mut expected = terrain.clone();
                paint_icon(
                    &mut expected,
                    side,
                    cave_position(&frame, center).unwrap(),
                    &icons[starrupture_assets::minimap::QUARTZ_CAVE_ICON],
                    0,
                    [255; 3],
                    (
                        icon_size(side),
                        if status == QuartzStatus::Depleted {
                            105
                        } else {
                            255
                        },
                    ),
                );
                assert_ne!(expected, terrain, "test icon must paint visible pixels");
                assert_eq!(
                    out, expected,
                    "revealed entrance should show a full icon at rotation {rotation}"
                );
            }
        }
    }

    #[test]
    fn widest_view_renders_the_outer_tile_and_respects_its_fog() {
        let center = [3 * TILE + 480; 2];
        let world = std::array::from_fn(|axis| {
            MAP_PIVOT[axis] + f64::from(center[axis]) * MAP_TILE_WORLD_UNITS / f64::from(TILE)
        });
        let zoom = Zoom::Farthest;
        let tiles: Vec<Image> = TerrainWindow::new(center, zoom)
            .wanted(tile_at(center))
            .into_iter()
            .map(|(x, y)| {
                (
                    (x, y),
                    Arc::from([x as u8 + 1, y as u8 + 1, 0, 255].repeat(TILE_SIZE * TILE_SIZE)),
                )
            })
            .collect();
        let mut fog = FogMask::for_minimap(world, true).unwrap();
        assert!(fog.set_tile([5, 3], &[255; FOG_TILE_SIDE * FOG_TILE_SIDE]));
        let frame = Frame {
            layer: TerrainLayer::Initial,
            side: MAX_SIDE,
            alpha: 255,
            center,
            heading: None,
            rotation: 45,
            zoom,
            fog_enabled: true,
            fog: Some(Arc::new(fog)),
            pin: None,
            revision: 0,
            markers: [None; 4],
            quartz_caves: Default::default(),
            landmark_unlocked: [false; 4],
            map_height: MAX_SIDE,
            zipline_visible: false,
            riding_zipline: false,
            zipline_route: None,
            show_zipline_routes: true,
            highlight_ridden_zipline: true,
            zipline_segments: Default::default(),
            zipline_highlight: Default::default(),
        };
        assert!(viewport_ready(&frame, &tiles));
        let mut pixels = vec![0; (MAX_SIDE * MAX_SIDE * 4) as usize];
        paint_heading_up(&mut pixels, &frame, &tiles);
        let at = |x: i32, y: i32| ((y * MAX_SIDE + x) * 4) as usize;
        assert_eq!(pixels[at(MAX_SIDE - 2, 1)..][..4], [6, 4, 0, 255]);
        assert_eq!(pixels[at(MAX_SIDE / 2, MAX_SIDE / 2)..][..4], FOGGED_TERRAIN);
    }

    #[test]
    fn terrain_seam_and_pin_stay_aligned_in_both_views() {
        let tiles: Vec<Image> = vec![
            ((2, 3), Arc::from([2, 0, 0, 255].repeat(TILE_SIZE * TILE_SIZE))),
            ((3, 3), Arc::from([3, 0, 0, 255].repeat(TILE_SIZE * TILE_SIZE))),
        ];
        let icons: [Pixels; ICON_COUNT] = std::array::from_fn(|index| {
            Arc::from(vec![
                if index == 1 {
                    255
                } else {
                    0
                };
                ICON_SIZE * ICON_SIZE * 4
            ])
        });
        let side = 224usize;
        let mut out = vec![0; side * side * 4];
        let frame = Frame {
            layer: TerrainLayer::Initial,
            side: side as i32,
            alpha: 255,
            zoom: Zoom::Normal,
            center: [1536, 1750],
            heading: Some(0),
            rotation: 0,
            pin: Some([1556, 1750]),
            revision: 0,
            markers: [None; 4],
            quartz_caves: Default::default(),
            landmark_unlocked: [false; 4],
            map_height: side as i32,
            zipline_visible: false,
            riding_zipline: false,
            zipline_route: None,
            show_zipline_routes: true,
            highlight_ridden_zipline: true,
            zipline_segments: Default::default(),
            zipline_highlight: Default::default(),
            fog_enabled: false,
            fog: None,
        };
        assert!(viewport_ready(&frame, &tiles));
        assert!(!viewport_ready(&frame, &tiles[..1]));
        let missing_fog = Frame {
            fog_enabled: true,
            ..frame.clone()
        };
        assert!(!viewport_ready(&missing_fog, &tiles));
        let unrelated_fog = Frame {
            fog: FogMask::new(MAP_PIVOT).map(Arc::new),
            ..missing_fog
        };
        assert!(!viewport_ready(&unrelated_fog, &tiles));
        compose(&mut out, &frame, &tiles, &icons);
        let pixel = |x, y: usize| (y * side + x) * 4;
        assert_eq!(out[pixel(111usize, 112)], 2);
        assert_eq!(out[pixel(112usize, 112)], 3);
        assert_eq!(&out[pixel(132usize, 112)..][..4], &[0, 243, 193, 255]);

        let east_up = Frame {
            heading: Some(90),
            rotation: 90,
            ..frame.clone()
        };
        compose(&mut out, &east_up, &tiles, &icons);
        assert_eq!(out[pixel(112usize, 113)], 2);
        assert_eq!(out[pixel(112usize, 112)], 3);
        assert_eq!(&out[pixel(112usize, 92)..][..4], &[0, 243, 193, 255]);

        let diagonal = Frame {
            heading: Some(45),
            rotation: 45,
            ..frame.clone()
        };
        compose(&mut out, &diagonal, &tiles, &icons);
        assert_eq!(out[pixel(98usize, 126)], 2);
        assert_eq!(out[pixel(112usize, 112)], 3);
        assert_eq!(&out[pixel(126usize, 98)..][..4], &[0, 243, 193, 255]);

        for (zoom, offset) in
            [(Zoom::Farthest, 10), (Zoom::Wide, 15), (Zoom::Close, 25), (Zoom::Nearest, 40)]
        {
            for rotation in [0, 90] {
                let scaled = Frame {
                    zoom,
                    rotation,
                    ..frame.clone()
                };
                compose(&mut out, &scaled, &tiles, &icons);
                let [x, y] = if rotation == 0 {
                    [112 + offset, 112]
                } else {
                    [112, 112 - offset]
                };
                assert_eq!(&out[pixel(x, y)..][..4], &[0, 243, 193, 255]);
                let (before, after) = if rotation == 0 {
                    (pixel(108, 142), pixel(112, 142))
                } else {
                    (pixel(142, 116), pixel(142, 112))
                };
                assert_eq!(out[before], 2);
                assert_eq!(out[after], 3);
            }
        }

        let mut fog = FogMask::new([-180_000., -40_000.]).unwrap();
        assert!(fog.set_tile([3, 3], &[255; FOG_TILE_SIDE * FOG_TILE_SIDE]));
        let fogged = Frame {
            fog_enabled: true,
            fog: Some(Arc::new(fog)),
            pin: Some([1516, 1750]),
            ..frame
        };
        assert!(viewport_ready(&fogged, &tiles));
        compose(&mut out, &fogged, &tiles, &icons);
        assert_eq!(&out[pixel(111usize, 112)..][..4], &[0, 0, 0, 255]);
        assert_eq!(&out[pixel(112usize, 112)..][..4], &[3, 0, 0, 255]);
        assert_eq!(&out[pixel(92usize, 112)..][..4], &[0, 243, 193, 255]);

        let fogged_east_up = Frame {
            rotation: 90,
            heading: Some(90),
            ..fogged
        };
        compose(&mut out, &fogged_east_up, &tiles, &icons);
        assert_eq!(&out[pixel(112usize, 113)..][..4], &[0, 0, 0, 255]);
        assert_eq!(&out[pixel(112usize, 112)..][..4], &[3, 0, 0, 255]);
        assert_eq!(&out[pixel(112usize, 132)..][..4], &[0, 243, 193, 255]);
    }
}
