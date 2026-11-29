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

fn destination_items(catalogue: &Catalogue, trace: &RailTrace) -> Option<BTreeSet<String>> {
    let mut accepted = BTreeSet::new();
    for requirement in trace.destination_requirements.as_ref()? {
        match requirement {
            RailSource::Recipe(id) => {
                accepted.extend(
                    catalogue.recipes.get(id)?.inputs.iter().map(|input| input.item.clone()),
                );
            }
            RailSource::Filter(ids) | RailSource::Cargo(ids) => {
                accepted.extend(ids.iter().cloned())
            }
        }
    }
    Some(accepted)
}

fn possible_items(catalogue: &Catalogue, trace: &RailTrace) -> (BTreeMap<String, u8>, bool) {
    let accepted = destination_items(catalogue, trace);
    let mut complete = trace.complete;
    let mut items = BTreeMap::new();
    for source in &trace.sources {
        match source {
            RailSource::Recipe(id) => {
                if let Some(recipe) = catalogue.recipes.get(id) {
                    if accepted.as_ref().is_none_or(|ids| ids.contains(&recipe.output.item)) {
                        *items.entry(recipe.output.item.clone()).or_default() |= 1;
                    }
                } else {
                    complete = false;
                }
            }
            RailSource::Filter(ids) | RailSource::Cargo(ids) => {
                let provenance = if matches!(source, RailSource::Cargo(_)) {
                    4
                } else {
                    2
                };
                for id in ids
                    .iter()
                    .filter(|id| accepted.as_ref().is_none_or(|items| items.contains(*id)))
                {
                    *items.entry(id.clone()).or_default() |= provenance;
                }
            }
        }
    }
    (items, complete)
}

fn supply_text(
    catalogue: &Catalogue,
    trace: &RailTrace,
) -> Option<(&'static str, String, Vec<String>)> {
    let (items, complete) = possible_items(catalogue, trace);
    let label = if items.len() > 1 {
        "Possible items"
    } else if !complete {
        "Possible item"
    } else {
        match items.values().next()? {
            1 => "Factory",
            2 => "Storage",
            4 => "Dispatcher",
            _ => "Rail supply",
        }
    };
    let mut rows = items.keys().filter_map(|id| catalogue.items.get(id)).collect::<Vec<_>>();
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    let first = rows.first()?;
    let (title, icons) = match rows.as_slice() {
        [_] => (first.name.clone(), vec![first.icon.clone()]),
        [a, b] => (format!("{} / {}", a.name, b.name), vec![a.icon.clone(), b.icon.clone()]),
        [a, b, rest @ ..] => {
            (format!("{} +{}", a.name, rest.len() + 1), vec![a.icon.clone(), b.icon.clone()])
        }
        [] => return None,
    };
    Some((label, title, icons))
}

impl State {
    fn new(catalogue: Arc<Prepared>, key: RailStatus, scale: f64) -> Self {
        let status_text = |label, title: &str| (label, title.into(), Vec::new());
        let (label, title, icons) = match &key {
            RailStatus::Disconnected => status_text("Disconnected", "Rail connection missing"),
            RailStatus::NoItem => status_text("Rail supply", "No item identified"),
            RailStatus::Error => status_text("Error", "Couldn’t trace this rail"),
            RailStatus::Supply(trace) => supply_text(&catalogue.catalogue, trace)
                .unwrap_or_else(|| status_text("Rail supply", "No item identified")),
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
    state: Box<State>,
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
    if !settings.show_diagnostics && window.as_ref().is_some_and(|w| w.state.icons.is_empty()) {
        *window = None;
    }
    if window.as_ref().is_none_or(|w| {
        w.state.key != source
            || w.state.scale != scale
            || !Arc::ptr_eq(&w.state.catalogue, &catalogue)
    }) {
        let state = State::new(catalogue, source, scale);
        *window = if settings.show_diagnostics || !state.icons.is_empty() {
            Window::open(state, location)
        } else {
            None
        };
    }
    if let Some(window) = window {
        // SAFETY: This sets only scalar position/style values on the owned non-activating HWND.
        unsafe {
            SetWindowPos(
                window.hwnd,
                HWND_TOPMOST,
                location.x,
                location.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}

impl Window {
    fn open(state: State, location: POINT) -> Option<Self> {
        let name = wide("StarRuptureOverlayRailTooltip");
        let state = Box::new(state);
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
                WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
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
            let points = outline().map(|point| POINT {
                x: state.pixels(point.x),
                y: state.pixels(point.y),
            });
            let region = CreatePolygonRgn(points.as_ptr(), points.len() as i32, WINDING);
            if !region.is_null() && SetWindowRgn(hwnd, region, 0) == 0 {
                DeleteObject(region);
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&*state as *const State) as isize);
            Some(Self {
                hwnd,
                state,
            })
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
                let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
                if let Some(state) = state.as_ref() {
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
                    let color = match state.key {
                        RailStatus::Error | RailStatus::Disconnected => ORANGE,
                        _ => CYAN,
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
