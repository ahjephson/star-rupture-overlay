//! Click-through rail source tooltip rendered with the Codex item catalogue.
use super::window::{
    CYAN, DIM, Drawing, Font, INK, ORANGE, PANEL, Thumbnails, TileStyle, rect, wide,
};
use crate::preferences::RailTooltipSettings;
use starrupture_assets::codex::{Catalogue, Prepared};
use starrupture_overlay_reader::codex::{RailSource, RailStatus, RailTrace};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    ptr::null_mut,
    rc::Rc,
    sync::Arc,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

const WIDTH: i32 = 348;
const HEIGHT: i32 = 78;
const ICON_SIDE: i32 = 52;

struct State {
    catalogue: Arc<Prepared>,
    key: RailStatus,
    scale: f64,
    label: &'static str,
    title: String,
    icons: Vec<String>,
    thumbnails: RefCell<Thumbnails>,
}

const FACTORY: u8 = 1;
const STORAGE: u8 = 2;
const DISPATCHER: u8 = 4;
const RAIL_SUPPLY: &str = "Rail supply";

fn required_items<'a>(
    catalogue: &'a Catalogue,
    requirements: &'a [RailSource],
) -> Option<BTreeSet<&'a str>> {
    let mut items = BTreeSet::new();
    for requirement in requirements {
        match requirement {
            RailSource::Recipe(id) => items
                .extend(catalogue.recipes.get(id)?.inputs.iter().map(|input| input.item.as_str())),
            RailSource::Filter(ids) | RailSource::Cargo(ids) => {
                items.extend(ids.iter().map(String::as_str));
            }
        }
    }
    Some(items)
}

fn supplied_items<'a>(
    catalogue: &'a Catalogue,
    sources: &'a [RailSource],
) -> Option<BTreeMap<&'a str, u8>> {
    let mut items = BTreeMap::new();
    for source in sources {
        match source {
            RailSource::Recipe(id) => {
                *items.entry(catalogue.recipes.get(id)?.output.item.as_str()).or_default() |=
                    FACTORY;
            }
            RailSource::Filter(ids) | RailSource::Cargo(ids) => {
                let provenance = if matches!(source, RailSource::Cargo(_)) {
                    DISPATCHER
                } else {
                    STORAGE
                };
                for id in ids {
                    *items.entry(id.as_str()).or_default() |= provenance;
                }
            }
        }
    }
    Some(items)
}

#[derive(Debug, PartialEq, Eq)]
enum Resolution<'a> {
    Empty,
    Indeterminate,
    Item {
        label: &'static str,
        id: &'a str,
    },
}

fn resolve_items<'a>(
    sources: &BTreeMap<&'a str, u8>,
    destinations: &BTreeSet<&'a str>,
) -> Resolution<'a> {
    let source = sources.first_key_value().map(|(&item, _)| item);
    let destination = destinations.first().copied();
    let item = |label, id| Resolution::Item {
        label,
        id,
    };
    let id = match (sources.len(), destinations.len(), source, destination) {
        (0, 0, _, _) => return Resolution::Empty,
        (0, 1, _, Some(id)) => return item("Expects (not connected)", id),
        (1, 0, Some(id), _) => return item("Provides (not connected)", id),
        (1, 1, Some(source), Some(destination)) if source == destination => source,
        (1, 2.., Some(id), _) | (2.., 1, _, Some(id)) => id,
        _ => return Resolution::Indeterminate,
    };
    let label = match sources.get(id) {
        Some(&FACTORY) => "Factory",
        Some(&STORAGE) => "Storage",
        Some(&DISPATCHER) => "Dispatcher",
        _ => RAIL_SUPPLY,
    };
    item(label, id)
}

fn trace_text(catalogue: &Catalogue, trace: &RailTrace) -> (&'static str, String, Vec<String>) {
    let diagnostic = |title: &str| (RAIL_SUPPLY, title.into(), Vec::new());
    let (Some(sources), Some(destinations)) = (
        supplied_items(catalogue, &trace.sources),
        required_items(catalogue, &trace.destination_requirements),
    ) else {
        return diagnostic("Indeterminate");
    };
    match resolve_items(&sources, &destinations) {
        Resolution::Empty if trace.unconfigured_source => diagnostic("No source item selected"),
        Resolution::Empty => diagnostic("No item identified"),
        Resolution::Indeterminate => diagnostic("Indeterminate"),
        Resolution::Item {
            label,
            id,
        } => catalogue
            .items
            .get(id)
            .map(|item| (label, item.name.clone(), vec![item.icon.clone()]))
            .unwrap_or_else(|| diagnostic("No item identified")),
    }
}

impl State {
    fn new(catalogue: Arc<Prepared>, key: RailStatus, scale: f64) -> Self {
        let (label, title, icons) = match &key {
            RailStatus::Trace(trace) => trace_text(&catalogue.catalogue, trace),
            RailStatus::Error => ("Error", "Couldn’t trace this rail".into(), Vec::new()),
        };
        Self {
            catalogue,
            key,
            scale,
            label,
            title,
            icons,
            thumbnails: Default::default(),
        }
    }

    fn pixels(&self, logical: i32) -> i32 {
        (f64::from(logical) * self.scale).round() as i32
    }
}

fn outline() -> [POINT; 5] {
    [
        POINT {
            x: 0,
            y: 0,
        },
        POINT {
            x: WIDTH - 1,
            y: 0,
        },
        POINT {
            x: WIDTH - 1,
            y: HEIGHT - 13,
        },
        POINT {
            x: WIDTH - 13,
            y: HEIGHT - 1,
        },
        POINT {
            x: 0,
            y: HEIGHT - 1,
        },
    ]
}

pub(super) struct Window {
    hwnd: HWND,
    state: Rc<RefCell<State>>,
    location: POINT,
}

pub(super) fn update(
    window: &mut Option<Window>,
    game: HWND,
    catalogue: Arc<Prepared>,
    source: RailStatus,
    settings: RailTooltipSettings,
) {
    let mut rect = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: The Win32 outputs are valid locals and the game HWND is borrowed for these calls.
    if unsafe { GetClientRect(game, &mut rect) == 0 || ClientToScreen(game, &mut origin) == 0 } {
        *window = None;
        return;
    }
    // SAFETY: The game HWND is borrowed for the synchronous DPI query.
    let dpi = unsafe { GetDpiForWindow(game) }.max(96);
    let scale = (f64::from(dpi) / 96.0 * settings.size.scale())
        .min(f64::from(rect.right) / f64::from(WIDTH + 40))
        .min(f64::from(rect.bottom) / f64::from(HEIGHT + 40));
    if scale < 0.65 {
        *window = None;
        return;
    }
    let pixels = |logical| (f64::from(logical) * scale).round() as i32;
    let location = POINT {
        x: origin.x + (rect.right / 2 + pixels(28)).min(rect.right - pixels(WIDTH + 12)),
        y: origin.y + (rect.bottom / 2 + pixels(29)).min(rect.bottom - pixels(HEIGHT + 12)),
    };
    if window.as_ref().is_none_or(|w| {
        let state = w.state.borrow();
        state.key != source || state.scale != scale || !Arc::ptr_eq(&state.catalogue, &catalogue)
    }) {
        let state = State::new(catalogue, source, scale);
        if !settings.show_diagnostics && state.icons.is_empty() {
            *window = None;
            return;
        }
        if let Some(current) = window.as_mut().filter(|w| w.state.borrow().scale == scale) {
            // Keep the address installed in GWLP_USERDATA and repaint the same window.
            current.state.replace(state);
            // SAFETY: Invalidation queues a paint for the owned window after the state update.
            unsafe { InvalidateRect(current.hwnd, null_mut(), 0) };
        } else {
            *window = Window::open(state, location, game);
        }
    }
    if let Some(current) = window {
        if !settings.show_diagnostics && current.state.borrow().icons.is_empty() {
            *window = None;
        } else {
            current.move_to(location);
            // SAFETY: The visibility check only queries this thread's owned window.
            if unsafe { IsWindowVisible(current.hwnd) } == 0 {
                current.follow(game);
            }
        }
    }
}

impl Window {
    pub(super) fn follow(&self, game: HWND) {
        crate::stacking::follow_game(self.hwnd, game);
    }

    pub(super) fn is_diagnostic(&self) -> bool {
        self.state.borrow().icons.is_empty()
    }

    fn open(state: State, location: POINT, game: HWND) -> Option<Self> {
        let name = wide("StarRuptureOverlayRailTooltip");
        // SAFETY: The class and title buffers are live during synchronous registration and
        // creation. The heap allocation stays live and at a stable address until after destruction.
        unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                lpszClassName: name.as_ptr(),
                hInstance: module,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return None;
            }
            let hwnd = CreateWindowExW(
                crate::stacking::EXTENDED_STYLE,
                name.as_ptr(),
                name.as_ptr(),
                WS_POPUP,
                location.x,
                location.y,
                state.pixels(WIDTH),
                state.pixels(HEIGHT),
                null_mut(),
                null_mut(),
                module,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return None;
            }
            // A transparent layered window passes input to the game even across processes.
            if SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) == 0 {
                DestroyWindow(hwnd);
                return None;
            }
            let points = outline().map(|point| POINT {
                x: state.pixels(point.x),
                y: state.pixels(point.y),
            });
            let region = CreatePolygonRgn(points.as_ptr(), points.len() as i32, WINDING);
            if !region.is_null() && SetWindowRgn(hwnd, region, 0) == 0 {
                DeleteObject(region);
            }
            let state = Rc::new(RefCell::new(state));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::as_ptr(&state) as isize);
            crate::stacking::follow_game(hwnd, game);
            Some(Self {
                hwnd,
                state,
                location,
            })
        }
    }

    fn move_to(&mut self, location: POINT) {
        if (self.location.x, self.location.y) == (location.x, location.y) {
            return;
        }
        // SAFETY: The handle belongs to this panel. Moving it leaves activation and z-order alone.
        if unsafe {
            SetWindowPos(
                self.hwnd,
                null_mut(),
                location.x,
                location.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
            )
        } != 0
        {
            self.location = location;
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: This window and its state are private to the UI thread. Clear the pointer before
        // teardown so a synchronous message during destruction cannot read the retained state.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_NCHITTEST => HTTRANSPARENT as isize,
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            // SAFETY: Each installed value points to the live UI-thread-owned State until Drop
            // clears it. Paint arguments and GDI resources remain live through EndPaint.
            unsafe {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut paint);
                let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<State>;
                if let Some(state) = state.as_ref()
                    && let Ok(state) = state.try_borrow()
                {
                    let drawing = Drawing::scaled(dc, state.scale);
                    drawing.polygon(&outline(), PANEL, DIM);
                    let accent = [
                        POINT {
                            x: 1,
                            y: 1,
                        },
                        POINT {
                            x: 3,
                            y: 1,
                        },
                        POINT {
                            x: 3,
                            y: HEIGHT - 2,
                        },
                        POINT {
                            x: 1,
                            y: HEIGHT - 2,
                        },
                    ];
                    let color = if state.icons.is_empty() {
                        ORANGE
                    } else {
                        CYAN
                    };
                    drawing.polygon(&accent, color, color);
                    let mut x = 14;
                    let mut cache = state.thumbnails.borrow_mut();
                    for icon in &state.icons {
                        drawing.icon(
                            &mut cache,
                            &state.catalogue,
                            Some(icon),
                            (x, 13),
                            ICON_SIDE,
                            TileStyle::default(),
                        );
                        x += ICON_SIDE + 6;
                    }
                    drawing.label(
                        &Font::new(state.pixels(15), 500),
                        state.label,
                        rect(x + 6, 14, WIDTH - 13, 38),
                        color,
                        DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                    drawing.label(
                        &Font::new(state.pixels(22), 600),
                        &state.title,
                        rect(x + 6, 36, WIDTH - 13, 65),
                        INK,
                        DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                }
                EndPaint(hwnd, &paint);
            }
            0
        }
        // SAFETY: Windows handles default messages for this native window class.
        _ => unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rail_item_resolution_uses_distinct_types_on_both_sides() {
        let one = BTreeMap::from([("acid", STORAGE)]);
        let many = BTreeMap::from([("acid", STORAGE), ("ore", FACTORY)]);
        let none = BTreeMap::new();
        let no_destination = BTreeSet::new();
        let acid = BTreeSet::from(["acid"]);
        let ore = BTreeSet::from(["ore"]);
        let multiple_destinations = BTreeSet::from(["acid", "ore"]);
        let item = |label, id| Resolution::Item {
            label,
            id,
        };

        assert_eq!(resolve_items(&none, &no_destination), Resolution::Empty);
        assert_eq!(resolve_items(&none, &acid), item("Expects (not connected)", "acid"));
        assert_eq!(resolve_items(&one, &no_destination), item("Provides (not connected)", "acid"));
        assert_eq!(resolve_items(&one, &acid), item("Storage", "acid"));
        assert_eq!(resolve_items(&one, &multiple_destinations), item("Storage", "acid"));
        assert_eq!(resolve_items(&many, &ore), item("Factory", "ore"));
        assert_eq!(resolve_items(&many, &BTreeSet::from(["water"])), item(RAIL_SUPPLY, "water"));
        for (sources, destinations) in [
            (&one, &ore),
            (&none, &multiple_destinations),
            (&many, &no_destination),
            (&many, &multiple_destinations),
        ] {
            assert_eq!(resolve_items(sources, destinations), Resolution::Indeterminate);
        }
    }
}
