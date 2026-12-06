//! On-demand modeless native dialogs. Each window owns a separate stable state allocation.
use crate::{
    connection::Connection,
    desktop,
    preferences::{self, GameExit, Preferences},
};
use anyhow::{Result, ensure};
mod diagnostics;
pub use diagnostics::self_test;
use std::{
    cell::{Cell, RefCell},
    fs,
    io::Read,
    path::{Path, PathBuf},
    rc::Rc,
};
use windows_sys::Win32::{
    Foundation::*,
    System::{DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*},
    UI::{Controls::*, Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*},
};

pub const SETTINGS: u16 = 101;
pub const ABOUT: u16 = 102;
pub const NOTICES: u16 = 103;
pub const EXIT_PROMPT: u16 = 104;
pub const OPEN_NOTICES: u32 = WM_APP + 11;
const REFRESH_ICON: u32 = WM_APP + 12;
const WAVE_SELECT_ALL: i32 = 195;
const WAVE_STAGE_FIELDS: [i32; 7] = [196, 197, 198, 199, 200, 201, 202];
#[derive(Clone)]
pub struct Context {
    pub preferences: Rc<Cell<Preferences>>,
    pub connection: Rc<RefCell<Connection>>,
    pub preferences_path: PathBuf,
    pub config: Option<PathBuf>,
    pub diagnostic: bool,
    pub minimap_status: Rc<RefCell<String>>,
    pub recipe_status: Rc<RefCell<String>>,
}
impl Context {
    pub fn diagnostic(path: PathBuf) -> Self {
        Self {
            preferences: Rc::new(Cell::new(Preferences::default())),
            connection: Rc::new(RefCell::new(Connection::default())),
            preferences_path: path,
            config: None,
            diagnostic: true,
            minimap_status: Rc::new(RefCell::new(String::new())),
            recipe_status: Rc::new(RefCell::new(String::new())),
        }
    }
}
struct State {
    heading_font: Cell<windows_sys::Win32::Graphics::Gdi::HFONT>,
    wave_tooltips: Cell<HWND>,
    window: Cell<HWND>,
    owner: HWND,
    kind: u16,
    context: Context,
    initial_startup: Cell<bool>,
    startup_read: Cell<bool>,
    shortcut: Cell<desktop::ShortcutState>,
}
impl Drop for State {
    fn drop(&mut self) {
        let font = self.heading_font.get();
        if !font.is_null() {
            // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match
            // their lengths. Owned GDI objects are restored/deselected before deletion;
            // stock/system objects remain borrowed.
            unsafe {
                windows_sys::Win32::Graphics::Gdi::DeleteObject(font);
            }
        }
    }
}
struct Dialog(Box<State>);
impl Drop for Dialog {
    fn drop(&mut self) {
        let window = self.0.window.get();
        if !window.is_null() {
            // SAFETY: Only this UI/fixture owner destroys its HWND; boxed callback state remains
            // alive until DestroyWindow completes, and stale handles are validated by Win32.
            unsafe {
                DestroyWindow(window);
            }
        }
    }
}
#[derive(Default)]
pub struct Dialogs {
    windows: Vec<Dialog>,
}
impl Dialogs {
    pub fn open(&mut self, kind: u16, owner: HWND, context: Context) -> Result<()> {
        // SAFETY: The initialization structure has its exact cbSize and supported class flags;
        // Windows reads it synchronously and retains no pointer to the local value.
        unsafe {
            InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_TAB_CLASSES | ICC_HOTKEY_CLASS,
            });
        }
        self.prune();
        if let Some(dialog) = self.windows.iter().find(|dialog| dialog.0.kind == kind) {
            let window = dialog.0.window.get();
            if !dialog.0.context.diagnostic {
                // SAFETY: The UI thread uses owned overlay/menu HWNDs and borrowed comparison
                // handles; native position/style values are scalar, and referenced menu/state
                // objects remain alive through synchronous dispatch.
                unsafe {
                    ShowWindow(window, SW_RESTORE);
                    SetForegroundWindow(window);
                }
            }
            return Ok(());
        }
        let mut state = Box::new(State {
            heading_font: Cell::new(std::ptr::null_mut()),
            wave_tooltips: Cell::new(std::ptr::null_mut()),
            window: Cell::new(std::ptr::null_mut()),
            owner,
            kind,
            context,
            initial_startup: Cell::new(false),
            startup_read: Cell::new(false),
            shortcut: Cell::new(desktop::ShortcutState::Missing),
        });
        // SAFETY: The registered callback has the Win32 ABI, class/title strings remain live during
        // creation, and any creation-state box stays at a stable address until after the new HWND
        // is destroyed.
        let window = unsafe {
            CreateDialogParamW(
                GetModuleHandleW(std::ptr::null()),
                std::ptr::without_provenance(kind as usize),
                owner,
                Some(procedure),
                (&mut *state as *mut State) as isize,
            )
        };
        ensure!(!window.is_null(), "Could not open dialog: {}", std::io::Error::last_os_error());
        if let Ok(icons) = crate::icons::Icons::load() {
            icons.set_window(window);
        }
        let diagnostic = state.context.diagnostic;
        self.windows.push(Dialog(state));
        if !diagnostic {
            // SAFETY: The UI thread uses owned overlay/menu HWNDs and borrowed comparison handles;
            // native position/style values are scalar, and referenced menu/state objects remain
            // alive through synchronous dispatch.
            unsafe {
                ShowWindow(window, SW_SHOWNORMAL);
                SetForegroundWindow(window);
            }
        }
        Ok(())
    }
    pub fn minimap_status_changed(&self) {
        for dialog in &self.windows {
            if dialog.0.kind == SETTINGS {
                text(dialog.0.window.get(), 213, &dialog.0.context.minimap_status.borrow());
            }
        }
    }
    pub fn prune(&mut self) {
        self.windows.retain(|dialog| !dialog.0.window.get().is_null());
    }
    pub fn translate(&self, message: &MSG) -> bool {
        self.windows.iter().any(|dialog| {
            let window = dialog.0.window.get();
            // SAFETY: These synchronous messages target owned UI controls/windows; scalar
            // parameters or initialized text/message buffers remain live until the call returns,
            // with no retained Rust pointers.
            !window.is_null() && unsafe { IsDialogMessageW(window, message) } != 0
        })
    }
    pub fn refresh_about(&self) {
        for dialog in &self.windows {
            if dialog.0.kind == ABOUT && !dialog.0.window.get().is_null() {
                refresh_about(&dialog.0);
            }
        }
    }
    pub fn refresh_recipe_status(&self) {
        for d in &self.windows {
            if d.0.kind == SETTINGS && !d.0.window.get().is_null() {
                text(d.0.window.get(), 154, &d.0.context.recipe_status.borrow());
                let window = d.0.window.get();
                // SAFETY: These synchronous messages target owned UI controls/windows; scalar
                // parameters or initialized text/message buffers remain live until the call
                // returns, with no retained Rust pointers.
                let recipe = unsafe { SendDlgItemMessageW(window, 155, TCM_GETCURSEL, 0, 0) } == 3;
                // SAFETY: These Win32 queries use scalar values or borrowed handles, validate
                // native handle identity themselves, and neither dereference Rust memory nor
                // transfer ownership.
                let visible = unsafe { GetWindowLongPtrW(GetDlgItem(window, 154), GWL_STYLE) }
                    as u32
                    & WS_VISIBLE
                    != 0;
                if recipe && visible != !d.0.context.recipe_status.borrow().is_empty() {
                    settings_tab(&d.0);
                }
            }
        }
    }
}
fn text(window: HWND, id: i32, value: &str) {
    // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
    // initialized text/message buffers remain live until the call returns, with no retained Rust
    // pointers.
    unsafe {
        SetDlgItemTextW(window, id, desktop::wide(value).as_ptr());
    }
}
fn error(state: &State, error: impl std::fmt::Display) {
    settings_message(state, &error.to_string());
}
fn settings_message(state: &State, value: &str) {
    text(state.window.get(), 114, value);
    settings_tab(state);
}
fn number_value(window: HWND, id: i32) -> Option<u16> {
    let mut value = [0u16; 16];
    // SAFETY: The owned edit control writes at most the declared UTF-16 buffer length.
    let count = unsafe { GetDlgItemTextW(window, id, value.as_mut_ptr(), value.len() as i32) };
    String::from_utf16_lossy(&value[..count as usize]).parse().ok()
}
fn checked(window: HWND, id: i32) -> bool {
    // SAFETY: The owned checkbox is queried synchronously with scalar parameters.
    unsafe { SendDlgItemMessageW(window, id, BM_GETCHECK, 0, 0) as u32 == BST_CHECKED }
}
fn refresh_wave_select_all(window: HWND) {
    let checked_count = WAVE_STAGE_FIELDS.into_iter().filter(|&id| checked(window, id)).count();
    let check_state = if checked_count == 0 {
        BST_UNCHECKED
    } else if checked_count == WAVE_STAGE_FIELDS.len() {
        BST_CHECKED
    } else {
        BST_INDETERMINATE
    };
    // SAFETY: This updates the owned aggregate checkbox using only scalar parameters.
    unsafe { SendDlgItemMessageW(window, WAVE_SELECT_ALL, BM_SETCHECK, check_state as usize, 0) };
}
fn selected(state: &State) -> Preferences {
    // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
    // initialized text/message buffers remain live until the call returns, with no retained Rust
    // pointers.
    let choice = unsafe { SendDlgItemMessageW(state.window.get(), 111, CB_GETCURSEL, 0, 0) };
    Preferences {
        wave_enabled: checked(state.window.get(), 180),
        raid_enabled: checked(state.window.get(), 225),
        raid_estimate: checked(state.window.get(), 226),
        wave_stages: {
            let window = state.window.get();
            preferences::WaveStages {
                stable: checked(window, 196),
                pre_wave: checked(window, 197),
                approaching: checked(window, 198),
                incinerating: checked(window, 199),
                cooling: checked(window, 200),
                growback: checked(window, 201),
                fadeout: checked(window, 202),
            }
        },
        startup_notification: checked(state.window.get(), 191),
        codex_enabled: checked(state.window.get(), 187),
        codex_shortcut: {
            let captured = captured_codex_shortcut(state);
            if captured.validate().is_ok() {
                captured
            } else {
                state.context.preferences.get().codex_shortcut
            }
        },
        compass: preferences::CompassSettings {
            // SAFETY: This synchronous scalar query targets the owned Compass dropdown.
            wait_for_map: unsafe {
                SendDlgItemMessageW(state.window.get(), 193, CB_GETCURSEL, 0, 0)
            } == 1,
            minimap_view: None,
            arrival_enabled: checked(state.window.get(), 181),
            arrival_metres: number_value(state.window.get(), 183).unwrap_or(0),
            departure_metres: number_value(state.window.get(), 185).unwrap_or(0),
        },
        minimap: preferences::MinimapSettings {
            enabled: checked(state.window.get(), 205),
            // SAFETY: These scalar selection queries target the owned Minimap dropdowns.
            view: if unsafe { SendDlgItemMessageW(state.window.get(), 204, CB_GETCURSEL, 0, 0) }
                == 1
            {
                preferences::MinimapView::HeadingUp
            } else {
                preferences::MinimapView::NorthUp
            },
            // SAFETY: The size dropdown belongs to this live dialog.
            size: match unsafe { SendDlgItemMessageW(state.window.get(), 207, CB_GETCURSEL, 0, 0) }
            {
                0 => preferences::MinimapSize::Small,
                2 => preferences::MinimapSize::Large,
                _ => preferences::MinimapSize::Medium,
            },
            transparency: number_value(state.window.get(), 215).unwrap_or(u16::MAX),
            hide_fog_of_war: checked(state.window.get(), 223),
            landmarks: [209, 210, 211, 212].map(|id| checked(state.window.get(), id)),
        },
        rail_tooltip: preferences::RailTooltipSettings {
            enabled: checked(state.window.get(), 216),
            aim_delay_ms: number_value(state.window.get(), 218).unwrap_or(0),
            // SAFETY: The size dropdown belongs to this live dialog.
            size: match unsafe { SendDlgItemMessageW(state.window.get(), 220, CB_GETCURSEL, 0, 0) }
            {
                0 => preferences::RailTooltipSize::Small,
                2 => preferences::RailTooltipSize::Large,
                _ => preferences::RailTooltipSize::Standard,
            },
            show_diagnostics: checked(state.window.get(), 221),
            show_endpoint_names: checked(state.window.get(), 224),
        },
        // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
        // initialized text/message buffers remain live until the call returns, with no retained
        // Rust pointers.
        compass_enabled: unsafe { SendDlgItemMessageW(state.window.get(), 174, BM_GETCHECK, 0, 0) }
            as u32
            == BST_CHECKED,
        // SAFETY: This synchronous query targets the owned countdown control.
        countdown_format: if unsafe {
            SendDlgItemMessageW(state.window.get(), 156, CB_GETCURSEL, 0, 0)
        } == 1
        {
            starrupture_observation_model::wave::CountdownFormat::Minutes
        } else {
            starrupture_observation_model::wave::CountdownFormat::Hours
        },
        game_exit: match choice {
            1 => GameExit::Ask,
            2 => GameExit::Exit,
            _ => GameExit::KeepRunning,
        },
        // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
        // initialized text/message buffers remain live until the call returns, with no retained
        // Rust pointers.
        recipe_tracker: unsafe {
            let captured = captured_shortcut(state);
            let valid = if captured.validate().is_ok() {
                captured
            } else {
                state.context.preferences.get().recipe_tracker
            };
            let (key, modifiers) = (valid.key, valid.modifiers);
            crate::preferences::RecipeSettings {
                enabled: SendDlgItemMessageW(state.window.get(), 150, BM_GETCHECK, 0, 0) as u32
                    == BST_CHECKED,
                double_click_pin: SendDlgItemMessageW(state.window.get(), 157, BM_GETCHECK, 0, 0)
                    as u32
                    == BST_CHECKED,
                key,
                modifiers,
                position: SendDlgItemMessageW(state.window.get(), 152, CB_GETCURSEL, 0, 0)
                    .clamp(0, crate::preferences::RecipeSettings::LEFT_POSITION.into())
                    as u8,
                scale: [75, 100, 125, 150][SendDlgItemMessageW(
                    state.window.get(),
                    153,
                    CB_GETCURSEL,
                    0,
                    0,
                )
                .clamp(0, 3) as usize],
            }
        },
    }
}
fn checked_startup(state: &State) -> bool {
    // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
    // initialized text/message buffers remain live until the call returns, with no retained Rust
    // pointers.
    unsafe { SendDlgItemMessageW(state.window.get(), 110, BM_GETCHECK, 0, 0) as u32 == BST_CHECKED }
}
fn read_shortcut(window: HWND, id: i32) -> (u16, u16) {
    // SAFETY: This synchronous message reads a scalar value from an owned hotkey control.
    let value = unsafe { SendDlgItemMessageW(window, id, HKM_GETHOTKEY, 0, 0) } as u16;
    let flags = value >> 8;
    let modifiers = ((flags & HOTKEYF_ALT as u16 != 0) as u16)
        | (((flags & HOTKEYF_CONTROL as u16 != 0) as u16) << 1)
        | (((flags & HOTKEYF_SHIFT as u16 != 0) as u16) << 2);
    (value & 0xff, modifiers)
}
fn captured_shortcut(state: &State) -> preferences::RecipeSettings {
    let (key, modifiers) = read_shortcut(state.window.get(), 151);
    preferences::RecipeSettings {
        key,
        modifiers,
        ..preferences::RecipeSettings::default()
    }
}
fn captured_codex_shortcut(state: &State) -> preferences::CodexShortcut {
    let (key, modifiers) = read_shortcut(state.window.get(), 189);
    preferences::CodexShortcut {
        key,
        modifiers,
    }
}
fn shortcut_text(state: &State) -> String {
    captured_shortcut(state).shortcut_label()
}
fn set_shortcut(window: HWND, recipe: preferences::RecipeSettings) {
    write_shortcut(window, 151, recipe.key, recipe.modifiers);
}
fn write_shortcut(window: HWND, id: i32, key: u16, modifiers: u16) {
    let flags = ((modifiers & 1 != 0) as u16 * HOTKEYF_ALT as u16)
        | ((modifiers & 2 != 0) as u16 * HOTKEYF_CONTROL as u16)
        | ((modifiers & 4 != 0) as u16 * HOTKEYF_SHIFT as u16);
    // SAFETY: This sends a scalar shortcut value to the owned hotkey control.
    unsafe { SendDlgItemMessageW(window, id, HKM_SETHOTKEY, (key | (flags << 8)) as usize, 0) };
}
fn dirty(state: &State) {
    let changed = checked_startup(state) != state.initial_startup.get()
        || selected(state) != state.context.preferences.get()
        || (selected(state).recipe_tracker.enabled && captured_shortcut(state).validate().is_err())
        || (selected(state).codex_enabled && captured_codex_shortcut(state).validate().is_err());
    // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only scalar
    // enabled/theme/invalidation state is changed or queried, with no Rust pointer retained.
    unsafe {
        EnableWindow(
            GetDlgItem(state.window.get(), IDOK),
            i32::from(changed && state.startup_read.get()),
        );
    }
}
fn create_wave_tooltips(window: HWND) -> HWND {
    use windows_sys::w;

    // SAFETY: Settings owns this popup. The class name is static and no creation data is passed.
    let tooltip = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            TOOLTIPS_CLASSW,
            std::ptr::null(),
            WS_POPUP | TTS_NOPREFIX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            window,
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    };
    if tooltip.is_null() {
        return tooltip;
    }

    let descriptions = [
        w!("The world is stable. The timer counts down to the next rupture."),
        w!("The final warning before the rupture begins."),
        w!("The rupture wave is underway and approaching."),
        w!("The first seven seconds of the heat phase."),
        w!("The rest of the heat phase, before the world starts to recover."),
        w!("The world is recovering after the wave, before conditions stabilise."),
        w!("The heat phase is active, but the overlay can't tell if it's incinerating or cooling."),
    ];
    for (id, description) in WAVE_STAGE_FIELDS.into_iter().zip(descriptions) {
        // SAFETY: The tooltip and checkboxes belong to Settings on the same thread. Win32 reads
        // the tool descriptor synchronously and can retain only the static, terminated text.
        unsafe {
            let mut tool = TTTOOLINFOW {
                cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
                uFlags: TTF_IDISHWND | TTF_SUBCLASS,
                hwnd: window,
                uId: GetDlgItem(window, id) as usize,
                lpszText: description.cast_mut(),
                ..Default::default()
            };
            if tool.uId != 0 {
                SendMessageW(tooltip, TTM_ADDTOOLW, 0, (&mut tool as *mut TTTOOLINFOW) as isize);
            }
        }
    }
    tooltip
}

fn settings_init(state: &State) {
    let window = state.window.get();
    state.wave_tooltips.set(create_wave_tooltips(window));
    // Match labels, checkbox backgrounds and the dialog to the native tab surface.
    // Windows owns the theme brush and updates it when the system theme changes.
    // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only scalar
    // enabled/theme/invalidation state is changed or queried, with no Rust pointer retained.
    unsafe {
        EnableThemeDialogTexture(window, ETDT_ENABLE | ETDT_USETABTEXTURE);
    }
    for (index, label) in
        ["General", "Wave timer", "Compass", "Recipe tracker", "Codex", "Minimap", "Rail tooltip"]
            .into_iter()
            .enumerate()
    {
        let mut label = desktop::wide(label);
        let item = TCITEMW {
            mask: TCIF_TEXT,
            pszText: label.as_mut_ptr(),
            ..Default::default()
        };
        // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
        // initialized text/message buffers remain live until the call returns, with no retained
        // Rust pointers.
        unsafe {
            SendDlgItemMessageW(
                window,
                155,
                TCM_INSERTITEMW,
                index,
                (&item as *const TCITEMW) as isize,
            );
        }
    }
    for label in ["Hours when needed (1:20:00)", "Total minutes (80:00)"] {
        // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
        // initialized text/message buffers remain live until the call returns, with no retained
        // Rust pointers.
        unsafe {
            SendDlgItemMessageW(
                window,
                156,
                CB_ADDSTRING,
                0,
                desktop::wide(label).as_ptr() as isize,
            );
        }
    }
    // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
    // initialized text/message buffers remain live until the call returns, with no retained Rust
    // pointers.
    unsafe {
        SendDlgItemMessageW(
            window,
            156,
            CB_SETCURSEL,
            usize::from(
                state.context.preferences.get().countdown_format
                    == starrupture_observation_model::wave::CountdownFormat::Minutes,
            ),
            0,
        );
    }
    // SAFETY: The checkbox belongs to this live settings dialog; the message retains no pointer.
    unsafe {
        SendDlgItemMessageW(
            window,
            174,
            BM_SETCHECK,
            usize::from(state.context.preferences.get().compass_enabled),
            0,
        );
    }
    let values = state.context.preferences.get();
    let stages = values.wave_stages;
    // SAFETY: These scalar messages target the owned raid settings checkboxes.
    unsafe {
        SendDlgItemMessageW(window, 225, BM_SETCHECK, usize::from(values.raid_enabled), 0);
        SendDlgItemMessageW(window, 226, BM_SETCHECK, usize::from(values.raid_estimate), 0);
    }
    for (id, enabled) in WAVE_STAGE_FIELDS.into_iter().zip([
        stages.stable,
        stages.pre_wave,
        stages.approaching,
        stages.incinerating,
        stages.cooling,
        stages.growback,
        stages.fadeout,
    ]) {
        // SAFETY: These scalar messages target the dialog's owned stage checkboxes.
        unsafe { SendDlgItemMessageW(window, id, BM_SETCHECK, usize::from(enabled), 0) };
    }
    refresh_wave_select_all(window);
    // SAFETY: These controls belong to this live dialog; messages retain no pointers.
    unsafe {
        for label in ["From the start", "After map unlock"] {
            SendDlgItemMessageW(
                window,
                193,
                CB_ADDSTRING,
                0,
                desktop::wide(label).as_ptr() as isize,
            );
        }
        SendDlgItemMessageW(window, 193, CB_SETCURSEL, usize::from(values.compass.wait_for_map), 0);
        for label in ["North up", "Heading up"] {
            SendDlgItemMessageW(
                window,
                204,
                CB_ADDSTRING,
                0,
                desktop::wide(label).as_ptr() as isize,
            );
        }
        SendDlgItemMessageW(
            window,
            204,
            CB_SETCURSEL,
            usize::from(values.minimap.view == preferences::MinimapView::HeadingUp),
            0,
        );
        for label in ["Small", "Medium", "Large"] {
            SendDlgItemMessageW(
                window,
                207,
                CB_ADDSTRING,
                0,
                desktop::wide(label).as_ptr() as isize,
            );
        }
        SendDlgItemMessageW(
            window,
            207,
            CB_SETCURSEL,
            match values.minimap.size {
                preferences::MinimapSize::Small => 0,
                preferences::MinimapSize::Medium => 1,
                preferences::MinimapSize::Large => 2,
            },
            0,
        );
        SendDlgItemMessageW(window, 205, BM_SETCHECK, usize::from(values.minimap.enabled), 0);
        SendDlgItemMessageW(window, 215, EM_SETLIMITTEXT, 3, 0);
        let rail = values.rail_tooltip;
        for label in ["Small", "Standard", "Large"] {
            SendDlgItemMessageW(
                window,
                220,
                CB_ADDSTRING,
                0,
                desktop::wide(label).as_ptr() as isize,
            );
        }
        let size = match rail.size {
            preferences::RailTooltipSize::Small => 0,
            preferences::RailTooltipSize::Standard => 1,
            preferences::RailTooltipSize::Large => 2,
        };
        SendDlgItemMessageW(window, 220, CB_SETCURSEL, size, 0);
        SendDlgItemMessageW(window, 216, BM_SETCHECK, usize::from(rail.enabled), 0);
        SendDlgItemMessageW(window, 221, BM_SETCHECK, usize::from(rail.show_diagnostics), 0);
        SendDlgItemMessageW(window, 224, BM_SETCHECK, usize::from(rail.show_endpoint_names), 0);
        SendDlgItemMessageW(window, 218, EM_SETLIMITTEXT, 3, 0);
        SendDlgItemMessageW(
            window,
            223,
            BM_SETCHECK,
            usize::from(values.minimap.hide_fog_of_war),
            0,
        );
        for (id, enabled) in [209, 210, 211, 212].into_iter().zip(values.minimap.landmarks) {
            SendDlgItemMessageW(window, id, BM_SETCHECK, usize::from(enabled), 0);
        }
        SendDlgItemMessageW(window, 180, BM_SETCHECK, usize::from(values.wave_enabled), 0);
        SendDlgItemMessageW(window, 191, BM_SETCHECK, usize::from(values.startup_notification), 0);
        SendDlgItemMessageW(window, 187, BM_SETCHECK, usize::from(values.codex_enabled), 0);
        SendDlgItemMessageW(
            window,
            181,
            BM_SETCHECK,
            usize::from(values.compass.arrival_enabled),
            0,
        );
        SendDlgItemMessageW(window, 183, EM_SETLIMITTEXT, 4, 0);
        SendDlgItemMessageW(window, 185, EM_SETLIMITTEXT, 4, 0);
    }
    text(window, 215, &values.minimap.transparency.to_string());
    text(window, 218, &values.rail_tooltip.aim_delay_ms.to_string());
    text(window, 183, &values.compass.arrival_metres.to_string());
    text(window, 185, &values.compass.departure_metres.to_string());
    let recipe = values.recipe_tracker;
    // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
    // initialized text/message buffers remain live until the call returns, with no retained Rust
    // pointers.
    unsafe {
        SendDlgItemMessageW(window, 150, BM_SETCHECK, usize::from(recipe.enabled), 0);
        SendDlgItemMessageW(window, 157, BM_SETCHECK, usize::from(recipe.double_click_pin), 0);

        for (id, labels) in [
            (152, vec!["Upper right", "Middle right", "Lower right", "Left"]),
            (153, vec!["75%", "100%", "125%", "150%"]),
        ] {
            for label in labels {
                SendDlgItemMessageW(
                    window,
                    id,
                    CB_ADDSTRING,
                    0,
                    desktop::wide(label).as_ptr() as isize,
                );
            }
        }
        SendDlgItemMessageW(window, 152, CB_SETCURSEL, recipe.position as usize, 0);
        SendDlgItemMessageW(
            window,
            153,
            CB_SETCURSEL,
            [75, 100, 125, 150].iter().position(|s| *s == recipe.scale).unwrap_or(1),
            0,
        );
    }
    text(window, 154, &state.context.recipe_status.borrow());
    set_shortcut(window, recipe);
    write_shortcut(window, 189, values.codex_shortcut.key, values.codex_shortcut.modifiers);
    for label in
        ["Keep running in the tray", "Ask before exiting", "Exit the overlay automatically"]
    {
        // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
        // initialized text/message buffers remain live until the call returns, with no retained
        // Rust pointers.
        unsafe {
            SendDlgItemMessageW(
                window,
                111,
                CB_ADDSTRING,
                0,
                desktop::wide(label).as_ptr() as isize,
            );
        }
    }
    let index = match state.context.preferences.get().game_exit {
        GameExit::KeepRunning => 0,
        GameExit::Ask => 1,
        GameExit::Exit => 2,
    };
    // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
    // initialized text/message buffers remain live until the call returns, with no retained Rust
    // pointers.
    unsafe {
        SendDlgItemMessageW(window, 111, CB_SETCURSEL, index, 0);
    }
    let startup = if state.context.diagnostic {
        Ok(None)
    } else {
        desktop::startup_value()
    };
    match startup {
        Ok(value) => {
            state.initial_startup.set(value.is_some());
            state.startup_read.set(true);
            // SAFETY: These synchronous messages target owned UI controls/windows; scalar
            // parameters or initialized text/message buffers remain live until the call returns,
            // with no retained Rust pointers.
            unsafe {
                SendDlgItemMessageW(
                    window,
                    110,
                    BM_SETCHECK,
                    if value.is_some() {
                        BST_CHECKED as usize
                    } else {
                        BST_UNCHECKED as usize
                    },
                    0,
                );
            }
        }
        Err(value) => {
            error(state, value);
            // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only
            // scalar enabled/theme/invalidation state is changed or queried, with no Rust pointer
            // retained.
            unsafe {
                EnableWindow(GetDlgItem(window, 110), 0);
            }
        }
    }
    if state.context.diagnostic {
        // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only
        // scalar enabled/theme/invalidation state is changed or queried, with no Rust pointer
        // retained.
        unsafe {
            EnableWindow(GetDlgItem(window, 113), 0);
        }
    } else {
        match desktop::shortcut_path()
            .and_then(|path| desktop::shortcut_state(&path, state.context.config.as_deref()))
        {
            Ok(value) => state.shortcut.set(value),
            Err(value) => error(state, value),
        }
    }
    shortcut_labels(state);
    settings_tab(state);
    dirty(state);
}
const RECIPE_FIELDS: [i32; 12] = [151, 152, 153, 154, 157, 166, 167, 168, 169, 171, 172, 173];
fn recipe_enablement(state: &State) {
    let window = state.window.get();
    let enabled =
        // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
        // initialized text/message buffers remain live until the call returns, with no retained
        // Rust pointers.
        unsafe { SendDlgItemMessageW(window, 150, BM_GETCHECK, 0, 0) } as u32 == BST_CHECKED;
    for id in RECIPE_FIELDS {
        // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only
        // scalar enabled/theme/invalidation state is changed or queried, with no Rust pointer
        // retained.
        unsafe {
            EnableWindow(GetDlgItem(window, id), i32::from(enabled));
        }
    }
}
fn settings_tab(state: &State) {
    recipe_enablement(state);
    let window = state.window.get();
    // SAFETY: The live tab control is queried synchronously with scalar parameters.
    let tab = unsafe { SendDlgItemMessageW(window, 155, TCM_GETCURSEL, 0, 0) };
    let tooltips = state.wave_tooltips.get();
    if !tooltips.is_null() {
        // SAFETY: The Settings-owned popup takes a scalar message to dismiss its visible tip.
        unsafe { SendMessageW(tooltips, TTM_POP, 0, 0) };
    }
    let groups = [
        vec![110, 111, 112, 113, 160, 161, 162, 164, 165, 191],
        [180, 170, 156, 194, WAVE_SELECT_ALL, 225, 226, 227]
            .into_iter()
            .chain(WAVE_STAGE_FIELDS)
            .collect(),
        vec![174, 192, 193, 175, 181, 182, 183, 184, 185, 186],
        std::iter::once(150).chain(RECIPE_FIELDS).collect(),
        vec![187, 188, 189, 190],
        vec![203, 204, 205, 206, 207, 208, 209, 210, 211, 212, 213, 214, 215, 223],
        (216..=222).chain([224]).collect(),
    ];
    for (index, ids) in groups.into_iter().enumerate() {
        for id in ids {
            // SAFETY: Only owned child HWND visibility and enabled state change on the UI thread.
            unsafe {
                ShowWindow(
                    GetDlgItem(window, id),
                    if tab == index as isize {
                        SW_SHOW
                    } else {
                        SW_HIDE
                    },
                );
                if index == 4 && id != 187 {
                    EnableWindow(GetDlgItem(window, id), i32::from(checked(window, 187)));
                }
                if index == 1 && !matches!(id, 180 | 225 | 227) {
                    let enabled = match id {
                        226 => checked(window, 225),
                        156 | 170 => {
                            checked(window, 180) || (checked(window, 225) && checked(window, 226))
                        }
                        _ => checked(window, 180),
                    };
                    EnableWindow(GetDlgItem(window, id), i32::from(enabled));
                }
                if index == 2 && id != 174 {
                    let enabled = checked(window, 174)
                        && (matches!(id, 175 | 181 | 192 | 193) || checked(window, 181));
                    EnableWindow(GetDlgItem(window, id), i32::from(enabled));
                }
                if index == 6 && id != 216 {
                    EnableWindow(GetDlgItem(window, id), i32::from(checked(window, 216)));
                }
            }
        }
    }
    // SAFETY: The scalar selection query and enabled-state update use owned dialog controls.
    let left_pins = unsafe { SendDlgItemMessageW(window, 152, CB_GETCURSEL, 0, 0) }
        == isize::from(preferences::RecipeSettings::LEFT_POSITION);
    // SAFETY: The size dropdown belongs to this settings dialog.
    unsafe { EnableWindow(GetDlgItem(window, 207), i32::from(!left_pins)) };
    text(
        window,
        206,
        if left_pins {
            "Size follows left pins"
        } else {
            "Size"
        },
    );
    text(window, 213, &state.context.minimap_status.borrow());
    let recipe = tab == 3;
    let has_status = !state.context.recipe_status.borrow().is_empty();
    let base_height = match tab {
        0 => 226,
        1 => 285,
        2 => 230,
        4 => 162,
        5 => 250,
        6 => 198,
        _ if has_status => 264,
        _ => 232,
    };
    let window = state.window.get();
    // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
    // identity themselves, and neither dereference Rust memory nor transfer ownership.
    let has_message = unsafe { GetWindowTextLengthW(GetDlgItem(window, 114)) } > 0;
    let height = base_height
        + if has_message {
            24
        } else {
            0
        };
    for (id, x, y, width, height) in [
        (155, 16, 35, 288, base_height - 64),
        (114, 16, base_height - 21, 288, 20),
        (IDCANCEL, 197, height - 21, 50, 14),
        (IDOK, 254, height - 21, 50, 14),
    ] {
        let mut rect = RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        };
        // SAFETY: The UI thread uses owned overlay/menu HWNDs and borrowed comparison handles;
        // native position/style values are scalar, and referenced menu/state objects remain alive
        // through synchronous dispatch.
        unsafe {
            MapDialogRect(window, &mut rect);
            SetWindowPos(
                GetDlgItem(window, id),
                std::ptr::null_mut(),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
    // SAFETY: The UI thread uses owned overlay/menu HWNDs and borrowed comparison handles; native
    // position/style values are scalar, and referenced menu/state objects remain alive through
    // synchronous dispatch.
    unsafe {
        ShowWindow(
            GetDlgItem(window, 114),
            if has_message {
                SW_SHOW
            } else {
                SW_HIDE
            },
        );
        ShowWindow(
            GetDlgItem(window, 154),
            if recipe && has_status {
                SW_SHOW
            } else {
                SW_HIDE
            },
        );
        let mut desired = RECT {
            left: 0,
            top: 0,
            right: 320,
            bottom: height,
        };
        MapDialogRect(window, &mut desired);
        let mut outer = RECT::default();
        let mut client = RECT::default();
        GetWindowRect(window, &mut outer);
        GetClientRect(window, &mut client);
        let wanted = desired.bottom + outer.bottom - outer.top - client.bottom;
        if outer.bottom - outer.top != wanted {
            SetWindowPos(
                window,
                std::ptr::null_mut(),
                0,
                0,
                outer.right - outer.left,
                wanted,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        windows_sys::Win32::Graphics::Gdi::InvalidateRect(window, std::ptr::null(), 1);
    }
}
fn shortcut_labels(state: &State) {
    text(state.window.get(), 112, state.shortcut.get().label());
    text(state.window.get(), 113, state.shortcut.get().action());
}
fn save_settings(state: &State) -> Result<()> {
    ensure!(
        state.startup_read.get(),
        "Startup registration could not be read; reopen Settings to retry"
    );
    let preferences = selected(state);
    if preferences.recipe_tracker.enabled {
        captured_shortcut(state).validate()?;
    }
    if preferences.codex_enabled {
        captured_codex_shortcut(state).validate()?;
    }
    ensure!(
        !preferences.codex_shortcut_conflicts(),
        "Choose different shortcuts for the Codex and recipe tracker."
    );
    preferences.recipe_tracker.validate()?;
    preferences.compass.validate()?;
    preferences.minimap.validate()?;
    preferences.rail_tooltip.validate()?;
    let desired = checked_startup(state);
    let previous = if state.context.diagnostic {
        None
    } else {
        desktop::startup_value()?
    };
    let changed = desired != previous.is_some();
    if changed && !state.context.diagnostic {
        let command = desired
            .then(|| desktop::startup_command(state.context.config.as_deref()))
            .transpose()?;
        desktop::set_startup(command.as_deref())?;
    }
    if let Err(error) = preferences::save(&state.context.preferences_path, preferences) {
        if changed
            && !state.context.diagnostic
            && let Err(rollback) = desktop::set_startup(previous.as_deref())
        {
            anyhow::bail!(
                "Could not save preferences: {error}. Could not restore startup registration: {rollback}"
            );
        }
        return Err(error);
    }
    state.context.preferences.set(preferences);
    Ok(())
}
const SUPPORTED_GAME: &str = "Update 3: Custom Game";
const SUPPORTED_GAME_VERSION: &str = "0.4.0 (build 130045)";
fn refresh_about(state: &State) {
    let window = state.window.get();
    let connection = state.context.connection.borrow();
    text(window, 121, connection.label());
    text(
        window,
        122,
        match connection.status {
            crate::connection::GameStatus::Running {
                supported: false,
                ..
            } => "A compatibility update is required for this game build.",
            crate::connection::GameStatus::Running {
                ..
            } if connection.connected => "Live game readings are available.",
            crate::connection::GameStatus::Running {
                ..
            } => "Waiting for a supported world and validated observations.",
            crate::connection::GameStatus::FeaturesDisabled {
                ..
            } => "Enable a HUD feature in Settings to connect its reader.",
            _ => "The overlay will connect when a supported game starts.",
        },
    );
    text(window, 124, connection.location());
    // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only scalar
    // enabled/theme/invalidation state is changed or queried, with no Rust pointer retained.
    unsafe {
        windows_sys::Win32::Graphics::Gdi::InvalidateRect(
            GetDlgItem(window, 142),
            std::ptr::null(),
            1,
        );
    }
}
fn support_details(connection: &Connection) -> String {
    format!(
        "StarRupture Overlay {}\r\nSource revision: {}\r\nConnection: {}\r\nSupported game: {} - {}\r\nWindows x64",
        env!("OVERLAY_APP_VERSION"),
        env!("OVERLAY_REVISION"),
        connection.label(),
        SUPPORTED_GAME,
        SUPPORTED_GAME_VERSION
    )
}
fn clipboard(owner: HWND, value: &str) -> Result<()> {
    let value = desktop::wide(value);
    // SAFETY: The movable allocation is checked before locking and sized for the full UTF-16 text.
    // The clipboard is opened before transfer; Windows owns the memory only after SetClipboardData
    // succeeds, otherwise this code frees it.
    let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(value.as_slice())) };
    ensure!(!memory.is_null(), "Clipboard allocation failed");
    let mut transferred = false;
    let result = (|| -> Result<()> {
        // SAFETY: The movable allocation is checked before locking and sized for the full UTF-16
        // text. The clipboard is opened before transfer; Windows owns the memory only after
        // SetClipboardData succeeds, otherwise this code frees it.
        let target = unsafe { GlobalLock(memory) };
        ensure!(!target.is_null(), "Clipboard memory unavailable");
        // SAFETY: GlobalLock returned writable storage for the complete UTF-16 value; its
        // allocation is disjoint from the Vec and stays locked through the copy.
        unsafe {
            std::ptr::copy_nonoverlapping(value.as_ptr(), target.cast(), value.len());
            GlobalUnlock(memory);
        }
        // SAFETY: The movable allocation is checked before locking and sized for the full UTF-16
        // text. The clipboard is opened before transfer; Windows owns the memory only after
        // SetClipboardData succeeds, otherwise this code frees it.
        ensure!(unsafe { OpenClipboard(owner) } != 0, "Clipboard is busy; try again");
        // SAFETY: The movable allocation is checked before locking and sized for the full UTF-16
        // text. The clipboard is opened before transfer; Windows owns the memory only after
        // SetClipboardData succeeds, otherwise this code frees it.
        let emptied = unsafe { EmptyClipboard() };
        // SAFETY: The movable allocation is checked before locking and sized for the full UTF-16
        // text. The clipboard is opened before transfer; Windows owns the memory only after
        // SetClipboardData succeeds, otherwise this code frees it.
        let copied = emptied != 0 && !unsafe { SetClipboardData(13, memory) }.is_null();
        // SAFETY: The movable allocation is checked before locking and sized for the full UTF-16
        // text. The clipboard is opened before transfer; Windows owns the memory only after
        // SetClipboardData succeeds, otherwise this code frees it.
        unsafe {
            CloseClipboard();
        }
        transferred = copied;
        ensure!(copied, "Could not copy support details");
        Ok(())
    })();
    if !transferred {
        // SAFETY: The movable allocation is checked before locking and sized for the full UTF-16
        // text. The clipboard is opened before transfer; Windows owns the memory only after
        // SetClipboardData succeeds, otherwise this code frees it.
        unsafe {
            GlobalFree(memory);
        }
    }
    result
}
fn notices() -> Result<String> {
    let root = std::env::current_exe()?
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Application directory unavailable"))?
        .to_owned();
    if !root.join("LICENSE").is_file() {
        return Ok(format!("{}\r\n\r\n{}\r\n\r\n{}\r\n\r\nComplete dependency notices are included with release packages.",include_str!("../../../LICENSE"),include_str!("../../../THIRD-PARTY-NOTICES.md"),include_str!("../assets/fonts/OFL.txt")).replace('\n',"\r\n"));
    }
    let mut paths = vec![root.join("LICENSE"), root.join("THIRD-PARTY-NOTICES.md")];
    fn collect(root: &Path, paths: &mut Vec<PathBuf>) -> Result<()> {
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                collect(&entry.path(), paths)?;
            } else if kind.is_file() {
                paths.push(entry.path());
            }
        }
        Ok(())
    }
    collect(&root.join("licenses"), &mut paths)?;
    paths.sort();
    let mut output = String::new();
    for path in paths {
        let remaining = 2_000_000usize.saturating_sub(output.len());
        let mut bytes = Vec::new();
        fs::File::open(&path)?.take(remaining as u64 + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= remaining, "Licence notices exceed the display limit");
        output.push_str(&format!("\r\n{}\r\n\r\n", path.strip_prefix(&root)?.display()));
        output.push_str(&String::from_utf8(bytes)?);
    }
    Ok(output.replace("\r\n", "\n").replace('\n', "\r\n"))
}
/// # Safety
/// Windows must supply valid parameters for this dialog resource; WM_INITDIALOG receives the
/// stable State box, which its Dialog owner retains until HWND destruction finishes.
unsafe extern "system" fn procedure(window: HWND, message: u32, w: usize, l: isize) -> isize {
    if message == WM_INITDIALOG {
        // SAFETY: WM_INITDIALOG/user data contains the stable State box retained by Dialog until
        // after DestroyWindow; the callback borrows it immutably and uses Cell/RefCell for
        // mutation.
        let state = unsafe { &*(l as *const State) };
        state.window.set(window);
        // SAFETY: This is an owned window on its UI thread; a stored creation-state pointer remains
        // boxed through HWND teardown, and changing native style bits does not transfer Rust
        // ownership.
        unsafe {
            SetWindowLongPtrW(window, GWLP_USERDATA, l);
        }
        if matches!(state.kind, SETTINGS | ABOUT) {
            use windows_sys::Win32::Graphics::Gdi::*;
            // SAFETY: These synchronous messages target owned UI controls/windows; scalar
            // parameters or initialized text/message buffers remain live until the call returns,
            // with no retained Rust pointers.
            let font = unsafe { SendMessageW(window, WM_GETFONT, 0, 0) } as HFONT;
            let mut description = LOGFONTW::default();
            // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match
            // their lengths. Owned GDI objects are restored/deselected before deletion;
            // stock/system objects remain borrowed.
            if unsafe {
                GetObjectW(
                    font,
                    std::mem::size_of::<LOGFONTW>() as i32,
                    (&mut description as *mut LOGFONTW).cast(),
                )
            } != 0
            {
                description.lfHeight = description.lfHeight * 17 / 9;
                description.lfWeight = 600;
                // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers
                // match their lengths. Owned GDI objects are restored/deselected before deletion;
                // stock/system objects remain borrowed.
                let heading = unsafe { CreateFontIndirectW(&description) };
                if !heading.is_null() {
                    state.heading_font.set(heading);
                    // SAFETY: These synchronous messages target owned UI controls/windows; scalar
                    // parameters or initialized text/message buffers remain live until the call
                    // returns, with no retained Rust pointers.
                    unsafe {
                        SendDlgItemMessageW(window, 140, WM_SETFONT, heading as usize, 1);
                    }
                }
            }
        }
        match state.kind {
            SETTINGS => settings_init(state),
            ABOUT => {
                if let Err(error) = crate::icons::set_about(window) {
                    eprintln!("About icon unavailable: {error}");
                }
                text(
                    window,
                    120,
                    concat!(
                        "Version ",
                        env!("OVERLAY_APP_VERSION"),
                        " · ",
                        env!("OVERLAY_BUILD_LABEL")
                    ),
                );
                text(window, 123, env!("OVERLAY_REVISION"));
                text(window, 144, SUPPORTED_GAME);
                text(window, 145, SUPPORTED_GAME_VERSION);
                refresh_about(state);
            }
            NOTICES => {
                // SAFETY: These synchronous messages target owned UI controls/windows; scalar
                // parameters or initialized text/message buffers remain live until the call
                // returns, with no retained Rust pointers.
                unsafe {
                    SendDlgItemMessageW(window, 130, EM_SETLIMITTEXT, 2_100_000, 0);
                }
                text(
                    window,
                    130,
                    &notices()
                        .unwrap_or_else(|error| format!("Could not load licence notices: {error}")),
                );
            }
            _ => {}
        }
        if state.kind == ABOUT {
            // SAFETY: The UI thread uses owned overlay/menu HWNDs and borrowed comparison handles;
            // native position/style values are scalar, and referenced menu/state objects remain
            // alive through synchronous dispatch.
            unsafe {
                windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(GetDlgItem(
                    window, IDCANCEL,
                ));
            }
            return 0;
        }
        return 1;
    }
    // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
    // identity themselves, and neither dereference Rust memory nor transfer ownership.
    let pointer = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *const State;
    if pointer.is_null() {
        return 0;
    }
    // SAFETY: WM_INITDIALOG/user data contains the stable State box retained by Dialog until after
    // DestroyWindow; the callback borrows it immutably and uses Cell/RefCell for mutation.
    let state = unsafe { &*pointer };
    match message {
        WM_NOTIFY if state.kind == SETTINGS && l != 0 => {
            // SAFETY: For WM_NOTIFY, nonzero lParam points to the notification header for this
            // synchronous callback; only the header is read.
            let notice = unsafe { &*(l as *const NMHDR) };
            if notice.idFrom == 155 && notice.code == TCN_SELCHANGE {
                settings_tab(state);
                return 1;
            }
            0
        }
        WM_DRAWITEM if w == 142 && l != 0 => {
            // SAFETY: This owner-draw message supplies the matching live native structure; the
            // callback only borrows it for the duration of message handling.
            let item = unsafe { &*(l as *const DRAWITEMSTRUCT) };
            // SAFETY: These synchronous messages target owned UI controls/windows; scalar
            // parameters or initialized text/message buffers remain live until the call returns,
            // with no retained Rust pointers.
            let font = unsafe { SendDlgItemMessageW(window, 121, WM_GETFONT, 0, 0) };
            let previous_font =
                // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers
                // match their lengths. Owned GDI objects are restored/deselected before deletion;
                // stock/system objects remain borrowed.
                unsafe { windows_sys::Win32::Graphics::Gdi::SelectObject(item.hDC, font as _) };
            // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match
            // their lengths. Owned GDI objects are restored/deselected before deletion;
            // stock/system objects remain borrowed.
            unsafe {
                windows_sys::Win32::Graphics::Gdi::FillRect(
                    item.hDC,
                    &item.rcItem,
                    windows_sys::Win32::Graphics::Gdi::GetSysColorBrush(
                        windows_sys::Win32::Graphics::Gdi::COLOR_3DFACE,
                    ),
                );
            }
            crate::status::draw_dot(
                item.hDC,
                item.rcItem,
                state.context.connection.borrow().indicator_colour(),
                // SAFETY: These Win32 queries use scalar values or borrowed handles, validate
                // native handle identity themselves, and neither dereference Rust memory nor
                // transfer ownership.
                unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(window) }.max(96),
                // SAFETY: These Win32 queries use scalar values or borrowed handles, validate
                // native handle identity themselves, and neither dereference Rust memory nor
                // transfer ownership.
                unsafe {
                    windows_sys::Win32::Graphics::Gdi::GetSysColor(
                        windows_sys::Win32::Graphics::Gdi::COLOR_3DFACE,
                    )
                },
            );
            // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match
            // their lengths. Owned GDI objects are restored/deselected before deletion;
            // stock/system objects remain borrowed.
            unsafe {
                windows_sys::Win32::Graphics::Gdi::SelectObject(item.hDC, previous_font);
            }
            1
        }
        WM_DPICHANGED if state.kind == ABOUT => {
            // SAFETY: Only scalar event data/IDs are queued to the retained UI HWND; no pointer to
            // a Rust stack value or borrow crosses the asynchronous message boundary.
            unsafe {
                PostMessageW(window, REFRESH_ICON, 0, 0);
            }
            0
        }
        REFRESH_ICON if state.kind == ABOUT => {
            if let Err(error) = crate::icons::set_about(window) {
                eprintln!("About icon unavailable: {error}");
            }
            1
        }
        WM_COMMAND => {
            let id = (w & 0xffff) as i32;
            let notification = (w >> 16) as u32;
            if id == IDCANCEL {
                // SAFETY: Only this UI/fixture owner destroys its HWND; boxed callback state
                // remains alive until DestroyWindow completes, and stale handles are validated by
                // Win32.
                unsafe {
                    DestroyWindow(window);
                }
                return 1;
            }
            match (state.kind, id) {
                (SETTINGS, WAVE_SELECT_ALL) if notification == BN_CLICKED => {
                    let enable = !WAVE_STAGE_FIELDS.into_iter().all(|id| checked(window, id));
                    for id in WAVE_STAGE_FIELDS {
                        // SAFETY: These scalar messages target the owned stage checkboxes.
                        unsafe {
                            SendDlgItemMessageW(window, id, BM_SETCHECK, usize::from(enable), 0)
                        };
                    }
                    refresh_wave_select_all(window);
                    dirty(state);
                }
                (SETTINGS, id) if notification == BN_CLICKED && WAVE_STAGE_FIELDS.contains(&id) => {
                    refresh_wave_select_all(window);
                    dirty(state);
                }
                (
                    SETTINGS,
                    110 | 111 | 150 | 151 | 152 | 153 | 156 | 157 | 174 | 180 | 181 | 183 | 185
                    | 187 | 189 | 191 | 193 | 204 | 205 | 207 | 209 | 210 | 211 | 212 | 215 | 216
                    | 223 | 218 | 220 | 221 | 224 | 225 | 226,
                ) if notification == BN_CLICKED
                    || notification == CBN_SELCHANGE
                    || notification == EN_CHANGE =>
                {
                    if matches!(id, 150 | 152 | 174 | 180 | 181 | 187 | 216 | 225 | 226) {
                        settings_tab(state);
                    }
                    dirty(state);
                }
                (SETTINGS, IDOK) => match save_settings(state) {
                    // SAFETY: Only this UI/fixture owner destroys its HWND; boxed callback state
                    // remains alive until DestroyWindow completes, and stale handles are validated
                    // by Win32.
                    Ok(()) => unsafe {
                        DestroyWindow(window);
                    },
                    Err(value) => error(state, value),
                },
                (SETTINGS, 113) if !state.context.diagnostic => {
                    match desktop::toggle_shortcut(state.context.config.as_deref()) {
                        Ok(value) => {
                            state.shortcut.set(if value {
                                desktop::ShortcutState::Current
                            } else {
                                desktop::ShortcutState::Missing
                            });
                            shortcut_labels(state);
                            settings_message(
                                state,
                                "Shortcut updated. This action takes effect immediately.",
                            );
                        }
                        Err(value) => error(state, value),
                    }
                }
                (ABOUT, 125 | 126) => {
                    let target = if id == 125 {
                        "https://github.com/ahjephson/star-rupture-overlay"
                    } else {
                        "https://github.com/ahjephson/star-rupture-overlay/issues"
                    };
                    if let Err(value) = desktop::open(window, target) {
                        text(window, 122, &value.to_string());
                    }
                }
                // SAFETY: Only scalar event data/IDs are queued to the retained UI HWND; no pointer
                // to a Rust stack value or borrow crosses the asynchronous message boundary.
                (ABOUT, 127) => unsafe {
                    PostMessageW(state.owner, OPEN_NOTICES, 0, 0);
                },
                (ABOUT, 128) => {
                    let details = support_details(&state.context.connection.borrow());
                    match clipboard(window, &details) {
                        Ok(()) => text(
                            window,
                            122,
                            "Support details copied. Personal paths and game data are excluded.",
                        ),
                        Err(value) => text(window, 122, &value.to_string()),
                    }
                }
                // SAFETY: Only scalar event data/IDs are queued to the retained UI HWND; no pointer
                // to a Rust stack value or borrow crosses the asynchronous message boundary.
                (EXIT_PROMPT, 131) => unsafe {
                    PostMessageW(state.owner, WM_CLOSE, 0, 0);
                    DestroyWindow(window);
                },
                _ => return 0,
            }
            1
        }
        WM_CLOSE => {
            // SAFETY: Only this UI/fixture owner destroys its HWND; boxed callback state remains
            // alive until DestroyWindow completes, and stale handles are validated by Win32.
            unsafe {
                DestroyWindow(window);
            }
            1
        }
        WM_NCDESTROY => {
            state.window.set(std::ptr::null_mut());
            // SAFETY: This is an owned window on its UI thread; a stored creation-state pointer
            // remains boxed through HWND teardown, and changing native style bits does not transfer
            // Rust ownership.
            unsafe {
                SetWindowLongPtrW(window, GWLP_USERDATA, 0);
            }
            0
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn support_details_exclude_process_ids_paths_and_game_data() {
        let mut connection = Connection::default();
        connection.update(crate::connection::GameStatus::Running {
            pid: 987654,
            creation_ticks: 123456,
            executable: r"D:\Private user\Game.exe".into(),
            supported: true,
        });
        let text = support_details(&connection);
        assert!(!text.contains("Private user"));
        assert!(!text.contains("987654"));
        assert!(!text.contains("123456"));
        assert!(text.contains(SUPPORTED_GAME));
        assert!(text.contains(SUPPORTED_GAME_VERSION));
    }
}
