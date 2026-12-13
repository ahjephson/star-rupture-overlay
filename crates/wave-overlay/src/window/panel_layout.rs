//! Game-client pixel positions and the temporary mouse-driven layout editor.
use super::{Preferences, hud_edge_inset, render};
use crate::preferences;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{
        ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    },
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            GetKeyState, MOD_ALT, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_CONTROL,
            VK_MENU, VK_SHIFT, VK_U, VK_Z,
        },
        WindowsAndMessaging::*,
    },
};

mod editor;
#[cfg(test)]
mod tests;
pub(super) use editor::FINISHED;

/// The previous-state bit is set on auto-repeated key-down messages.
pub(crate) const KEY_WAS_DOWN: isize = 1 << 30;

pub(crate) fn is_undo_key(key: usize) -> bool {
    // SAFETY: These scalar queries read modifier state for the current UI thread's input queue.
    key == VK_Z as usize
        && unsafe {
            GetKeyState(VK_CONTROL.into()) < 0
                && GetKeyState(VK_SHIFT.into()) >= 0
                && GetKeyState(VK_MENU.into()) >= 0
        }
}

pub(crate) type Offset = [i32; 2];
type Positions = [Option<Offset>; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Side {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Left,
    Right,
    Custom,
}

impl Mode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Summary {
    pub(crate) label: &'static str,
    pub(crate) shared_scale: bool,
    pub(crate) preview: Option<Preview>,
    pub(crate) presets: [Option<Preview>; 2],
}

impl Default for Summary {
    fn default() -> Self {
        Self {
            label: "Left",
            shared_scale: true,
            preview: None,
            presets: [None; 2],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Preview {
    viewport: Viewport,
    panels: [Bounds; 3],
    positions: Positions,
    side: Option<Side>,
    fit_on_attach: bool,
}

impl Preview {
    pub(crate) fn moved(mut self, panel: usize, delta: Offset, screen: RECT) -> Self {
        let bounds = &mut self.panels[panel];
        let span = [screen.right - screen.left, screen.bottom - screen.top];
        let origin = std::array::from_fn(|i| {
            bounds.origin[i]
                + (f64::from(delta[i]) * f64::from(self.viewport.client[i])
                    / f64::from(span[i].max(1)))
                .round() as i32
        });
        let origin = clamp(origin, bounds.size, self.viewport.client);
        if bounds.origin != origin {
            bounds.origin = origin;
            self.positions[panel] = Some(origin);
        }
        self
    }

    pub(crate) fn fit(self, area: RECT) -> (RECT, [RECT; 3]) {
        let width = area.right - area.left;
        let height = area.bottom - area.top;
        let scale = (f64::from(width) / f64::from(self.viewport.client[0]))
            .min(f64::from(height) / f64::from(self.viewport.client[1]));
        let scale_px = |pixels| (f64::from(pixels) * scale).round() as i32;
        let [screen_width, screen_height] = self.viewport.client.map(scale_px);
        let origin =
            [area.left + (width - screen_width) / 2, area.top + (height - screen_height) / 2];
        let screen = Bounds {
            origin,
            size: [screen_width, screen_height],
        }
        .rect();
        let panels = self.panels.map(|panel| {
            let rect = panel.rect();
            RECT {
                left: origin[0] + scale_px(rect.left),
                top: origin[1] + scale_px(rect.top),
                right: screen.right.min(origin[0] + scale_px(rect.right)),
                bottom: screen.bottom.min(origin[1] + scale_px(rect.bottom)),
            }
        });
        (screen, panels)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Placement {
    pub(crate) position: Option<Offset>,
    pub(crate) side: Option<Side>,
}

impl Placement {
    pub(crate) fn automatic_origin(self, origin: Offset, width: i32, client_width: i32) -> Offset {
        if self.side == Some(Side::Right) {
            [client_width - origin[0] - width, origin[1]]
        } else {
            origin
        }
    }

    pub(crate) fn recipe_settings(
        self,
        mut settings: preferences::RecipeSettings,
    ) -> preferences::RecipeSettings {
        if self.side.is_some() {
            settings.position = preferences::RecipeSettings::LEFT_POSITION;
        }
        settings
    }
}
const RESIZE_SETTLE: Duration = Duration::from_millis(600);
pub(super) const HOTKEY: usize = 1493;

pub(super) fn shortcut_available(preferences: Preferences) -> bool {
    let is_layout_key = |key, modifiers| key == VK_U && modifiers == MOD_ALT as u16;
    !(preferences.codex_enabled
        && is_layout_key(preferences.codex_shortcut.key, preferences.codex_shortcut.modifiers)
        || preferences.recipe_tracker.enabled
            && is_layout_key(preferences.recipe_tracker.key, preferences.recipe_tracker.modifiers))
}

#[derive(Default)]
enum Shortcut {
    #[default]
    Inactive,
    Registered,
    RetryAt(Instant),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Panel {
    Timer,
    Pins,
    Minimap,
}
impl Panel {
    const ALL: [Self; 3] = [Self::Timer, Self::Pins, Self::Minimap];

    fn label(self) -> &'static str {
        match self {
            Self::Timer => "Timer",
            Self::Pins => "Pinned requirements",
            Self::Minimap => "Minimap",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Viewport {
    client: Offset,
    monitor: Offset,
    dpi: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Geometry {
    origin: Offset,
    viewport: Viewport,
}

impl Geometry {
    fn game(window: HWND) -> Option<Self> {
        let mut rect = RECT::default();
        let mut origin = POINT::default();
        let mut monitor = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: The game HWND is borrowed for queries. Output structs are initialized and
        // writable through each synchronous call. No game or monitor state is changed.
        let dpi = unsafe {
            if window.is_null()
                || IsIconic(window) != 0
                || GetClientRect(window, &mut rect) == 0
                || !(320..=32_767).contains(&rect.right)
                || !(240..=32_767).contains(&rect.bottom)
                || ClientToScreen(window, &mut origin) == 0
                || GetMonitorInfoW(
                    MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST),
                    &mut monitor,
                ) == 0
            {
                return None;
            }
            GetDpiForWindow(window)
        };
        (dpi != 0).then_some(Self {
            origin: [origin.x, origin.y],
            viewport: Viewport {
                client: [rect.right, rect.bottom],
                monitor: [
                    monitor.rcMonitor.right - monitor.rcMonitor.left,
                    monitor.rcMonitor.bottom - monitor.rcMonitor.top,
                ],
                dpi,
            },
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Saved {
    viewport: Option<Viewport>,
    positions: Positions,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    side: Option<Side>,
    #[serde(default)]
    custom: bool,
    #[serde(default)]
    fit_on_attach: bool,
}
impl Saved {
    fn read(path: &Path) -> Result<Option<Self>> {
        let saved = preferences::read_json::<Option<Self>>(path)?.flatten();
        if let Some(saved) = saved
            && let Some(viewport) = saved.viewport
        {
            let [width, height] = viewport.client;
            ensure!(
                (320..=32_767).contains(&width)
                    && (240..=32_767).contains(&height)
                    && viewport.monitor.into_iter().all(|value| value > 0)
                    && viewport.dpi > 0
                    && saved
                        .positions
                        .into_iter()
                        .flatten()
                        .all(|[x, y]| { (0..width).contains(&x) && (0..height).contains(&y) }),
                "Invalid saved panel layout"
            );
        }
        ensure!(
            saved.is_none_or(|saved| saved.viewport.is_some() || saved.positions == [None; 3]),
            "Custom panel positions require a saved viewport"
        );
        Ok(saved.filter(|saved| {
            saved.custom || saved.side.is_some() || saved.positions.iter().any(Option::is_some)
        }))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Bounds {
    origin: Offset,
    size: Offset,
}

impl Bounds {
    fn rect(self) -> RECT {
        RECT {
            left: self.origin[0],
            top: self.origin[1],
            right: self.origin[0] + self.size[0],
            bottom: self.origin[1] + self.size[1],
        }
    }

    fn contains(self, [x, y]: Offset) -> bool {
        let rect = self.rect();
        (rect.left..rect.right).contains(&x) && (rect.top..rect.bottom).contains(&y)
    }
}

pub(crate) fn clamp(position: Offset, size: Offset, viewport: Offset) -> Offset {
    std::array::from_fn(|i| position[i].clamp(0, (viewport[i] - size[i]).max(0)))
}

fn defaults(
    viewport: Viewport,
    preferences: Preferences,
    recipe_panel: &crate::recipe_tracker::Panel,
    side: Option<Side>,
) -> [Bounds; 3] {
    let [w, h] = viewport.client;
    let gap = hud_edge_inset(w);
    let placement = Placement {
        side,
        ..Placement::default()
    };
    let recipe = placement.recipe_settings(preferences.recipe_tracker);
    let column = crate::recipe_tracker::left_column_width(viewport.client, recipe, false);
    let client = RECT {
        right: w,
        bottom: h,
        ..Default::default()
    };
    let (map_size, map) = crate::compass::minimap_layout(
        client,
        POINT::default(),
        preferences.minimap.size.percent(),
        column,
    )
    .unwrap_or((
        160,
        POINT {
            x: gap,
            y: h - 160,
        },
    ));
    let (pins_position, pins_size) = recipe_panel
        .preview_layout(viewport.client, recipe, preferences.minimap.size)
        .unwrap_or(([gap, h / 2], [190, 100]));
    let [timer_width, timer_height] = timer_size(
        viewport.client,
        Preferences {
            recipe_tracker: recipe,
            ..preferences
        },
        false,
        preferences.wave_enabled,
        preferences.raid_enabled,
    );
    let bounds = [
        Bounds {
            origin: [gap, gap],
            size: [timer_width, timer_height.max(60)],
        },
        Bounds {
            origin: pins_position,
            size: pins_size,
        },
        Bounds {
            origin: [map.x, map.y],
            size: [map_size; 2],
        },
    ];
    bounds.map(|bounds| Bounds {
        origin: clamp(
            placement.automatic_origin(bounds.origin, bounds.size[0], w),
            bounds.size,
            viewport.client,
        ),
        ..bounds
    })
}

#[derive(Clone, Default)]
pub(crate) struct Store {
    path: PathBuf,
    saved: Rc<Cell<Option<Saved>>>,
}

impl Store {
    fn replace(&self, saved: Option<Saved>) -> Result<()> {
        preferences::write_json(&self.path, &saved)?;
        self.saved.set(saved);
        Ok(())
    }

    pub(crate) fn with_mode(
        &self,
        mode: Mode,
        draft: Option<Preview>,
        save_settings: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let previous = self.saved.get();
        let saved = match (mode, draft) {
            (Mode::Custom, Some(preview)) => Saved {
                viewport: Some(preview.viewport),
                positions: preview.positions,
                side: preview.side,
                custom: true,
                fit_on_attach: preview.fit_on_attach,
            },
            (Mode::Custom, None) => Saved {
                custom: true,
                ..previous.unwrap_or(Saved {
                    viewport: None,
                    positions: [None; 3],
                    side: None,
                    custom: false,
                    fit_on_attach: false,
                })
            },
            (Mode::Left | Mode::Right, _) => Saved {
                viewport: None,
                positions: [None; 3],
                side: Some(if mode == Mode::Left {
                    Side::Left
                } else {
                    Side::Right
                }),
                custom: false,
                fit_on_attach: false,
            },
        };
        self.replace(Some(saved))?;
        if let Err(error) = save_settings() {
            if let Err(rollback) = self.replace(previous) {
                anyhow::bail!(
                    "Could not save Settings: {error:#}. Could not restore panel positions: {rollback:#}"
                );
            }
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn diagnostic(path: PathBuf) -> Self {
        Self {
            path,
            ..Self::default()
        }
    }
}

#[derive(Default)]
pub(super) struct Layout {
    store: Store,
    viewport: Option<Viewport>,
    last_viewport: Option<Viewport>,
    mismatch: Option<(Viewport, Instant)>,
    editor: Option<editor::Editor>,
    shortcut: Shortcut,
}

impl Layout {
    pub(super) fn load(path: PathBuf) -> Self {
        let saved = Saved::read(&path).unwrap_or_else(|error| {
            eprintln!("Could not load panel positions: {error:#}");
            None
        });
        Self {
            store: Store {
                path,
                saved: Rc::new(Cell::new(saved)),
            },
            ..Self::default()
        }
    }

    pub(super) fn store(&self) -> Store {
        self.store.clone()
    }

    pub(super) fn placement(&self, panel: Panel) -> Placement {
        Placement {
            position: self
                .store
                .saved
                .get()
                .filter(|saved| saved.viewport == self.viewport)
                .and_then(|saved| saved.positions[panel as usize]),
            side: self.store.saved.get().and_then(|saved| saved.side),
        }
    }

    pub(super) fn uses_pause_layout(&self, preferences: Preferences) -> bool {
        self.mode(preferences) != Mode::Custom
    }

    fn mode(&self, preferences: Preferences) -> Mode {
        let saved = self.store.saved.get();
        let side = saved.and_then(|saved| saved.side);
        if saved.is_some_and(|saved| saved.custom || saved.positions.iter().any(Option::is_some))
            || (side.is_none()
                && preferences.recipe_tracker.position
                    != preferences::RecipeSettings::LEFT_POSITION)
        {
            Mode::Custom
        } else if side == Some(Side::Right) {
            Mode::Right
        } else {
            Mode::Left
        }
    }

    pub(super) fn summary(
        &self,
        preferences: Preferences,
        recipe: &crate::recipe_tracker::Panel,
    ) -> Summary {
        let side = self.store.saved.get().and_then(|saved| saved.side);
        let shared_scale = side.is_some()
            || preferences.recipe_tracker.position == preferences::RecipeSettings::LEFT_POSITION;
        let label = self.mode(preferences).label();
        let saved = self.store.saved.get();
        let known_viewport =
            self.viewport.or(saved.and_then(|saved| saved.viewport)).or(self.last_viewport);
        let viewport = known_viewport.unwrap_or(Viewport {
            client: [1920, 1080],
            monitor: [1920, 1080],
            dpi: 96,
        });
        let offsets = saved
            .filter(|saved| saved.viewport == Some(viewport))
            .map_or([None; 3], |saved| saved.positions);
        let make_preview = |side, positions: Positions| {
            let default_bounds = defaults(viewport, preferences, recipe, side);
            let panels = std::array::from_fn(|i| {
                let bounds = default_bounds[i];
                Bounds {
                    origin: positions[i].map_or(bounds.origin, |offset| {
                        clamp(offset, bounds.size, viewport.client)
                    }),
                    ..bounds
                }
            });
            Some(Preview {
                viewport,
                panels,
                positions,
                side,
                fit_on_attach: known_viewport.is_none()
                    || saved.is_some_and(|saved| saved.fit_on_attach && self.viewport.is_none()),
            })
        };
        Summary {
            label,
            shared_scale,
            preview: make_preview(side, offsets),
            presets: [Side::Left, Side::Right].map(|side| make_preview(Some(side), [None; 3])),
        }
    }

    pub(super) fn editing(&self) -> bool {
        self.editor.is_some()
    }

    pub(super) fn sync_shortcut(&mut self, owner: HWND, allowed: bool) {
        match (allowed, &self.shortcut) {
            (false, _) => {
                if matches!(self.shortcut, Shortcut::Registered) {
                    // SAFETY: The shortcut belongs to this overlay HWND and UI thread.
                    unsafe { UnregisterHotKey(owner, HOTKEY as i32) };
                }
                self.shortcut = Shortcut::Inactive;
            }
            (true, Shortcut::Registered) => {}
            (true, Shortcut::RetryAt(at)) if Instant::now() < *at => {}
            (true, _) => {
                // SAFETY: Register a scalar hotkey ID on this thread's owned overlay HWND.
                self.shortcut = if unsafe {
                    RegisterHotKey(owner, HOTKEY as i32, MOD_ALT | MOD_NOREPEAT, u32::from(VK_U))
                } != 0
                {
                    Shortcut::Registered
                } else {
                    Shortcut::RetryAt(Instant::now() + Duration::from_secs(1))
                };
            }
        }
    }

    pub(super) fn owns_shortcut(&self) -> bool {
        matches!(self.shortcut, Shortcut::Registered)
    }

    pub(super) fn observe(&mut self, game: HWND, visible: bool) {
        let geometry = visible.then(|| Geometry::game(game)).flatten();
        if let Some(editor) = self.editor.take_if(|editor| {
            !visible
                || editor.game() != game
                || geometry.is_some_and(|geometry| geometry != editor.geometry())
        }) && editor.game() == game
            && editor.game_is_live()
        {
            editor.restore_game_focus();
        }
        self.set_viewport(geometry.map(|value| value.viewport), Instant::now());
    }

    fn set_viewport(&mut self, viewport: Option<Viewport>, now: Instant) {
        self.viewport = viewport;
        self.last_viewport = viewport.or(self.last_viewport);
        let Some((saved, viewport)) = self.store.saved.get().zip(viewport) else {
            self.mismatch = None;
            return;
        };
        if saved.viewport.is_none() || (saved.viewport == Some(viewport) && !saved.fit_on_attach) {
            self.mismatch = None;
            return;
        }
        match self.mismatch {
            Some((pending, since)) if pending == viewport => {
                if now.saturating_duration_since(since) >= RESIZE_SETTLE {
                    // Apply defaults immediately on mismatch. Clear the old on-disk layout once
                    // the new size settles, without depending on a live timing or terrain sample.
                    let reset =
                        if let Some(reference) = saved.viewport.filter(|_| saved.fit_on_attach) {
                            let positions = saved.positions.map(|position| {
                                position.map(|position| {
                                    std::array::from_fn(|i| {
                                        (i64::from(position[i]) * i64::from(viewport.client[i])
                                            / i64::from(reference.client[i]))
                                            as i32
                                    })
                                })
                            });
                            Some(Saved {
                                viewport: Some(viewport),
                                positions,
                                fit_on_attach: false,
                                ..saved
                            })
                        } else {
                            (saved.custom || saved.side.is_some()).then_some(Saved {
                                viewport: None,
                                positions: [None; 3],
                                fit_on_attach: false,
                                ..saved
                            })
                        };
                    self.mismatch = None;
                    if let Err(error) = self.store.replace(reset) {
                        self.store.saved.set(reset);
                        eprintln!("Could not reset saved panel positions: {error:#}");
                    }
                }
            }
            _ => self.mismatch = Some((viewport, now)),
        }
    }

    pub(super) fn open(
        &mut self,
        owner: HWND,
        game: HWND,
        preferences: Preferences,
        recipe: &crate::recipe_tracker::Panel,
    ) -> Result<()> {
        if self.editor.is_some() {
            return Ok(());
        }
        let geometry = Geometry::game(game)
            .ok_or_else(|| anyhow::anyhow!("Open the game window to move the panels."))?;
        let viewport = geometry.viewport;
        let default_bounds = [None, Some(Side::Left), Some(Side::Right)]
            .map(|side| defaults(viewport, preferences, recipe, side));
        let positions = self
            .store
            .saved
            .get()
            .filter(|saved| saved.viewport == Some(viewport))
            .map_or([None; 3], |saved| saved.positions);
        let side = self.store.saved.get().and_then(|saved| saved.side);
        let custom = self.store.saved.get().is_some_and(|saved| saved.custom);
        let editor =
            editor::Editor::new(owner, game, geometry, default_bounds, positions, side, custom)?;
        editor.show()?;
        self.editor = Some(editor);
        Ok(())
    }

    pub(super) fn finish(&mut self, handle: HWND, game: HWND) -> Result<()> {
        let Some(editor) =
            self.editor.take_if(|editor| editor.handle() == handle && editor.finished())
        else {
            return Ok(());
        };
        let same_game = game == editor.game() && editor.game_is_live();
        let result = (|| {
            if let Some((positions, side, custom)) = editor.accepted()
                && same_game
                && Geometry::game(game).is_none_or(|current| current == editor.geometry())
            {
                let viewport = editor.geometry().viewport;
                let saved = (custom || side.is_some() || positions.iter().any(Option::is_some))
                    .then_some(Saved {
                        viewport: Some(viewport),
                        positions,
                        side,
                        custom,
                        fit_on_attach: false,
                    });
                self.store.replace(saved)?;
                self.viewport = Some(viewport);
                self.mismatch = None;
            }
            Ok(())
        })();
        if same_game {
            editor.restore_game_focus();
        }
        result
    }
}

pub(crate) fn diagnostic_summary() -> Summary {
    Layout::default().summary(Preferences::default(), &crate::recipe_tracker::Panel::new())
}

pub(super) fn timer_size(
    [width, height]: Offset,
    preferences: Preferences,
    paused: bool,
    wave: bool,
    raid: bool,
) -> Offset {
    let column_width = crate::recipe_tracker::left_column_width(
        [width, height],
        preferences.recipe_tracker,
        paused,
    )
    .filter(|&width| width >= 180)
    .unwrap_or_else(|| ((f64::from(width) * 0.087).round() as i32).max(180));
    [column_width, render::panel_height(wave_height(height), wave, raid)]
}

pub(super) fn wave_height(height: i32) -> i32 {
    ((f64::from(height) * 0.059).round() as i32).max(60) + render::STAGE_TOP_PADDING
}
