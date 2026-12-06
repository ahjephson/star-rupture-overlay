//! Click-through rail source tooltip rendered with the Codex item catalogue.
use super::window::{
    CYAN, DIM, Drawing, Font, INK, ORANGE, PANEL, Thumbnails, TileStyle, rect, wide,
};
use crate::preferences::RailTooltipSettings;
use starrupture_assets::codex::{Catalogue, Prepared};
use starrupture_overlay_reader::codex::{RailBuildingEndpoint, RailSource, RailStatus, RailTrace};
use std::{
    borrow::Cow,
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
const DETAIL_WIDTH: i32 = 424;
const DETAIL_ROW: i32 = 22;
const ICON_SIDE: i32 = 52;

struct State {
    catalogue: Arc<Prepared>,
    key: RailStatus,
    scale: f64,
    size: [i32; 2],
    label: Cow<'static, str>,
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
) -> (BTreeSet<&'a str>, bool) {
    let mut items = BTreeSet::new();
    let mut unresolved = false;
    for requirement in requirements {
        match requirement {
            RailSource::Recipe(id) => {
                if let Some(recipe) = catalogue.recipes.get(id) {
                    items.extend(recipe.inputs.iter().map(|input| input.item.as_str()));
                } else {
                    unresolved = true;
                }
            }
            RailSource::Filter(ids) | RailSource::Cargo(ids) => {
                items.extend(ids.iter().map(String::as_str));
            }
        }
    }
    (items, unresolved)
}

fn supplied_items<'a>(
    catalogue: &'a Catalogue,
    sources: &'a [RailSource],
) -> (BTreeMap<&'a str, u8>, bool) {
    let mut items = BTreeMap::new();
    let mut unresolved = false;
    for source in sources {
        match source {
            RailSource::Recipe(id) => {
                let output = catalogue
                    .recipes
                    .get(id)
                    .map(|recipe| &recipe.output.item)
                    .or_else(|| catalogue.drill_recipe_outputs.get(id));
                if let Some(output) = output {
                    *items.entry(output.as_str()).or_default() |= FACTORY;
                } else {
                    unresolved = true;
                }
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
    (items, unresolved)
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
    [source_absent, destination_absent]: [bool; 2],
) -> Resolution<'a> {
    let source = sources.first_key_value().map(|(&item, _)| item);
    let destination = destinations.first().copied();
    let item = |label, id| Resolution::Item {
        label,
        id,
    };
    let id = match (sources.len(), destinations.len(), source, destination) {
        (0, 0, _, _) => return Resolution::Empty,
        (0, 1, _, Some(id)) => {
            return item(
                if source_absent {
                    "Expects (not connected)"
                } else {
                    "Expects"
                },
                id,
            );
        }
        (1, 0, Some(id), _) => {
            return item(
                if destination_absent {
                    "Provides (not connected)"
                } else {
                    "Provides"
                },
                id,
            );
        }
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
    let (sources, unknown_source) = supplied_items(catalogue, &trace.sources);
    let (destinations, unknown_destination) =
        required_items(catalogue, &trace.destination_requirements);
    match resolve_items(
        &sources,
        &destinations,
        [
            trace.sources.is_empty() && !trace.source_unresolved && !trace.unconfigured_source,
            trace.destination_requirements.is_empty() && !trace.destination_unresolved,
        ],
    ) {
        Resolution::Empty
            if trace.unconfigured_source && !unknown_source && !unknown_destination =>
        {
            diagnostic("No source item selected")
        }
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
    fn new(catalogue: Arc<Prepared>, key: RailStatus, scale: f64, size: [i32; 2]) -> Self {
        let (label, title, icons) = match &key {
            RailStatus::Trace(trace) => trace_text(&catalogue.catalogue, trace),
            RailStatus::Error => ("Error", "Couldn’t trace this rail".into(), Vec::new()),
        };
        let label = if size[0] == DETAIL_WIDTH && !icons.is_empty() {
            route_label(&endpoint_details(&catalogue.catalogue.buildings, &key), label)
        } else {
            Cow::Borrowed(label)
        };
        Self {
            catalogue,
            key,
            scale,
            size,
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

#[derive(Clone, Copy, Default)]
struct EndpointDetails<'a> {
    name: Option<(&'a str, bool)>,
    building_type: Option<&'a str>,
}

fn building_details<'a>(
    buildings: &'a BTreeMap<String, starrupture_assets::codex::Building>,
    endpoint: &RailBuildingEndpoint,
) -> Option<&'a str> {
    let id = endpoint.placement.as_deref()?;
    buildings
        .get(id)
        .or_else(|| {
            let base = id.strip_suffix("_Variant").or_else(|| id.strip_suffix("Variant"))?;
            buildings.get(base)
        })
        .map(|building| building.name.as_str())
}

#[derive(Default)]
struct RouteDetails<'a> {
    source: EndpointDetails<'a>,
    destinations: Vec<EndpointDetails<'a>>,
    additional_destinations: usize,
}

impl<'a> RouteDetails<'a> {
    fn rows(&self) -> impl Iterator<Item = (&'static str, (&'a str, bool))> {
        let destination_label = if self.destinations.len() + self.additional_destinations > 1 {
            "Destinations"
        } else {
            "Destination"
        };
        self.source.name.map(|name| ("Source", name)).into_iter().chain(
            self.destinations.iter().filter_map(|endpoint| endpoint.name).enumerate().map(
                move |(i, name)| {
                    (
                        if i == 0 {
                            destination_label
                        } else {
                            ""
                        },
                        name,
                    )
                },
            ),
        )
    }
}

fn endpoint_details<'a>(
    buildings: &'a BTreeMap<String, starrupture_assets::codex::Building>,
    status: &'a RailStatus,
) -> RouteDetails<'a> {
    let RailStatus::Trace(trace) = status else {
        return RouteDetails::default();
    };
    let resolve = |endpoint: &'a RailBuildingEndpoint| {
        let standard_name = building_details(buildings, endpoint);
        EndpointDetails {
            name: endpoint
                .custom_name
                .as_deref()
                .map(|name| (name, false))
                .or_else(|| standard_name.map(|name| (name, true))),
            building_type: if endpoint.storage {
                Some("Storage")
            } else {
                standard_name
            },
        }
    };
    RouteDetails {
        source: trace.source_endpoint.as_ref().map(resolve).unwrap_or_default(),
        destinations: trace.destination_endpoints.iter().map(resolve).collect(),
        additional_destinations: trace.additional_destinations,
    }
}

fn route_label(details: &RouteDetails<'_>, label: &'static str) -> Cow<'static, str> {
    if let (Some(source), Some(destination)) = (
        details.source.building_type,
        details.destinations.first().and_then(|endpoint| endpoint.building_type),
    ) && details.additional_destinations == 0
        && details.destinations.iter().all(|endpoint| endpoint.building_type == Some(destination))
    {
        return Cow::Owned(format!("{source} → {destination}"));
    }
    Cow::Borrowed(label)
}

fn tooltip_size(details: &RouteDetails<'_>, detailed: bool) -> [i32; 2] {
    let rows = if detailed {
        (details.rows().count() + usize::from(details.additional_destinations > 0)) as i32
    } else {
        0
    };
    if rows > 0 {
        [DETAIL_WIDTH, HEIGHT + 6 + rows * DETAIL_ROW]
    } else {
        [WIDTH, HEIGHT]
    }
}

fn outline([width, height]: [i32; 2]) -> [POINT; 5] {
    [
        POINT {
            x: 0,
            y: 0,
        },
        POINT {
            x: width - 1,
            y: 0,
        },
        POINT {
            x: width - 1,
            y: height - 13,
        },
        POINT {
            x: width - 13,
            y: height - 1,
        },
        POINT {
            x: 0,
            y: height - 1,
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
    let size @ [width, height] = tooltip_size(
        &if settings.show_endpoint_names {
            endpoint_details(&catalogue.catalogue.buildings, &source)
        } else {
            RouteDetails::default()
        },
        settings.show_endpoint_names,
    );
    let scale = (f64::from(dpi) / 96.0 * settings.size.scale())
        .min(f64::from(rect.right) / f64::from(width + 40))
        .min(f64::from(rect.bottom) / f64::from(height + 40));
    if scale < 0.65 {
        *window = None;
        return;
    }
    let pixels = |logical| (f64::from(logical) * scale).round() as i32;
    let location = POINT {
        x: origin.x + (rect.right / 2 + pixels(28)).min(rect.right - pixels(width + 12)),
        y: origin.y + (rect.bottom / 2 + pixels(29)).min(rect.bottom - pixels(height + 12)),
    };
    if window.as_ref().is_none_or(|w| {
        let state = w.state.borrow();
        state.key != source
            || state.scale != scale
            || state.size != size
            || !Arc::ptr_eq(&state.catalogue, &catalogue)
    }) {
        let state = State::new(catalogue, source, scale, size);
        if !settings.show_diagnostics && state.icons.is_empty() {
            *window = None;
            return;
        }
        if let Some(current) = window.as_mut().filter(|w| {
            let state = w.state.borrow();
            state.scale == scale && state.size == size
        }) {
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

    pub(super) fn is_detailed(&self) -> bool {
        self.state.borrow().size[0] == DETAIL_WIDTH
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
                state.pixels(state.size[0]),
                state.pixels(state.size[1]),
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
            let points = outline(state.size).map(|point| POINT {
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
                    let [width, height] = state.size;
                    drawing.polygon(&outline(state.size), PANEL, DIM);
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
                            y: height - 2,
                        },
                        POINT {
                            x: 1,
                            y: height - 2,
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
                        &state.label,
                        rect(x + 6, 14, width - 13, 38),
                        color,
                        DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                    drawing.label(
                        &Font::new(state.pixels(22), 600),
                        &state.title,
                        rect(x + 6, 36, width - 13, 65),
                        INK,
                        DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                    if width == DETAIL_WIDTH {
                        let font = Font::new(state.pixels(15), 500);
                        let italic = Font::with_style(state.pixels(15), 500, true);
                        let mut y = 74;
                        let details =
                            endpoint_details(&state.catalogue.catalogue.buildings, &state.key);
                        for (role, (name, default_name)) in details.rows() {
                            drawing.label(
                                &font,
                                role,
                                rect(15, y, 108, y + DETAIL_ROW),
                                CYAN,
                                DT_SINGLELINE,
                            );
                            drawing.label(
                                if default_name {
                                    &italic
                                } else {
                                    &font
                                },
                                name,
                                rect(112, y, width - 13, y + DETAIL_ROW),
                                INK,
                                DT_SINGLELINE | DT_END_ELLIPSIS,
                            );
                            y += DETAIL_ROW;
                        }
                        if details.additional_destinations > 0 {
                            drawing.label(
                                &font,
                                &format!("+{} more destinations", details.additional_destinations),
                                rect(112, y, width - 13, y + DETAIL_ROW),
                                INK,
                                DT_SINGLELINE,
                            );
                        }
                    }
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
    fn only_details_mode_makes_room_for_available_endpoint_names() {
        let buildings = BTreeMap::from([(
            "/Game/Depot".into(),
            starrupture_assets::codex::Building {
                name: "Storage Depot".into(),
                icon: String::new(),
                category: 0,
                materials: Vec::new(),
                add_platform: false,
                add_pillar: false,
                unlocks: Vec::new(),
                core_progression: false,
                crafting: None,
            },
        )]);
        let trace = RailTrace {
            sources: Vec::new(),
            destination_requirements: Vec::new(),
            unconfigured_source: false,
            source_unresolved: false,
            destination_unresolved: false,
            source_endpoint: Some(RailBuildingEndpoint {
                placement: Some("/Game/Depot_Variant".into()),
                custom_name: None,
                storage: false,
            }),
            destination_endpoints: vec![
                RailBuildingEndpoint {
                    placement: Some("/Game/Depot".into()),
                    custom_name: Some("North Depot".into()),
                    storage: true,
                },
                RailBuildingEndpoint {
                    placement: Some("/Game/Depot".into()),
                    custom_name: Some("South Depot".into()),
                    storage: true,
                },
            ],
            additional_destinations: 0,
        };
        let status = RailStatus::Trace(trace);
        let details = endpoint_details(&buildings, &status);
        assert_eq!(
            details.rows().collect::<Vec<_>>(),
            [
                ("Source", ("Storage Depot", true)),
                ("Destinations", ("North Depot", false)),
                ("", ("South Depot", false)),
            ]
        );
        assert_eq!(route_label(&details, "Factory"), "Storage Depot → Storage");
        assert_eq!(tooltip_size(&details, false), [WIDTH, HEIGHT]);
        assert_eq!(tooltip_size(&details, true), [DETAIL_WIDTH, HEIGHT + 6 + 3 * DETAIL_ROW]);
        assert_eq!(
            tooltip_size(
                &RouteDetails {
                    additional_destinations: 1,
                    ..details
                },
                true
            ),
            [DETAIL_WIDTH, HEIGHT + 6 + 4 * DETAIL_ROW]
        );
        assert_eq!(tooltip_size(&RouteDetails::default(), true), [WIDTH, HEIGHT]);
    }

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

        assert_eq!(resolve_items(&none, &no_destination, [true; 2]), Resolution::Empty);
        assert_eq!(resolve_items(&none, &acid, [true; 2]), item("Expects (not connected)", "acid"));
        assert_eq!(
            resolve_items(&one, &no_destination, [true; 2]),
            item("Provides (not connected)", "acid")
        );
        assert_eq!(resolve_items(&one, &acid, [true; 2]), item("Storage", "acid"));
        assert_eq!(resolve_items(&one, &multiple_destinations, [true; 2]), item("Storage", "acid"));
        assert_eq!(resolve_items(&many, &ore, [true; 2]), item("Factory", "ore"));
        assert_eq!(
            resolve_items(&many, &BTreeSet::from(["water"]), [true; 2]),
            item(RAIL_SUPPLY, "water")
        );
        assert_eq!(resolve_items(&none, &acid, [false, true]), item("Expects", "acid"));
        assert_eq!(resolve_items(&one, &no_destination, [true, false]), item("Provides", "acid"));
        assert_eq!(resolve_items(&one, &ore, [false; 2]), Resolution::Indeterminate);
        for (sources, destinations) in [
            (&one, &ore),
            (&none, &multiple_destinations),
            (&many, &no_destination),
            (&many, &multiple_destinations),
        ] {
            assert_eq!(resolve_items(sources, destinations, [true; 2]), Resolution::Indeterminate);
        }
    }
}
