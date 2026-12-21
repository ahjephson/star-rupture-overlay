//! On-demand modeless native dialogs. Each window owns a separate stable state allocation.
use crate::{
    connection::Connection,
    desktop,
    preferences::{self, GameExit, Preferences},
};
use anyhow::{Result, ensure};
mod cave_preview;
mod diagnostics;
mod notices_scroll;
mod setting_help;
mod settings_style;
pub(crate) mod updates;
pub use diagnostics::self_test;
pub(crate) use diagnostics::{capture, capture_paint};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
};
pub(crate) use updates::latest_stable;
use windows_sys::Win32::{
    Foundation::*,
    System::{DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*},
    UI::{Controls::*, Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*},
};

mod layout_preview;
use crate::window::panel_layout::{KEY_WAS_DOWN, Mode, is_undo_key};

pub const SETTINGS: u16 = 101;
pub const ABOUT: u16 = 102;
const NOTICES: u16 = 103;
pub const EXIT_PROMPT: u16 = 104;
const PREFERENCES_WARNING: u16 = 105;
pub const SAVE_DIAGNOSTICS: u32 = WM_APP + 41;
pub const OPEN_NOTICES: u32 = WM_APP + 11;
pub const OPEN_SETTINGS_ERROR: u32 = WM_APP + 48;
const REFRESH_ICON: u32 = WM_APP + 12;
const SETTINGS_NAV: i32 = 155;
const SETTINGS_PAGE_HEADING: i32 = 228;
const SETTINGS_CLOSE: i32 = 230;
const SETTINGS_ICON: i32 = 231;
const SETTINGS_MESSAGE: i32 = 114;
const SETTINGS_FOOTER: i32 = 282;
const ABOUT_FOOTER: i32 = 272;
const ABOUT_PATH: i32 = 124;
const NOTICES_TEXT: i32 = 130;
const NOTICES_FOOTER: i32 = 281;
const PREFERENCES_WARNING_FOOTER: i32 = 120;
const PREFERENCES_WARNING_EXPLANATION: i32 = 136;
const PREFERENCES_WARNING_COPY: i32 = 138;
const PREFERENCES_WARNING_FEEDBACK: i32 = 139;
const PREFERENCES_WARNING_DETAIL: i32 = 137;
const NOTICES_DEPENDENCIES: i32 = 133;
const NOTICES_FONT: i32 = 134;
const SETTINGS_SECTION_HEADINGS: [i32; 9] =
    [160, 164, 175, 172, 173, 208, 194, 247, ZIPLINE_DISPLAY_HEADING];
const ZIPLINE_PILLAR: i32 = 211;
const ZIPLINE_DISPLAY_HEADING: i32 = 256;
const ZIPLINE_ROUTES: i32 = 255;
const ZIPLINE_HIGHLIGHT: i32 = 254;
const CAVE_TOGGLE: i32 = 249;
const SETTINGS_GROUPS: [&str; 4] = ["App", "Timers", "Gameplay info", "Navigation"];
// The first value indexes the existing page controls. The second indexes the sidebar group.
const BASE_ATTACK_PAGE: usize = 8;
const PANEL_LAYOUT_PAGE: usize = 9;
const LAYOUT_CHOICE: i32 = 241;
const LAYOUT_PREVIEW: i32 = 245;
const LAYOUT_UNDO: i32 = 246;
const SETTINGS_PAGES: [(usize, i32, &str); 10] = [
    (0, 0, "General"),
    (updates::PAGE, 0, "Updates"),
    (PANEL_LAYOUT_PAGE, 0, "Panel layout"),
    (1, 1, "Wave timer"),
    (BASE_ATTACK_PAGE, 1, "Base attack timer"),
    (4, 2, "Codex"),
    (3, 2, "Pinned requirements"),
    (6, 2, "Rail tooltip"),
    (2, 3, "Compass"),
    (5, 3, "Minimap"),
];
const WAVE_SELECT_ALL: i32 = 195;
const WAVE_STAGE_FIELDS: [i32; 7] = [196, 197, 198, 199, 200, 201, 202];
#[derive(Clone)]
pub struct Context {
    pub preferences: Rc<Cell<Preferences>>,
    pub connection: Rc<RefCell<Connection>>,
    pub preferences_path: PathBuf,
    pub(crate) preferences_diagnostics: Rc<preferences::Diagnostics>,
    pub config: Option<PathBuf>,
    pub diagnostic: bool,
    pub diagnostics_ready: Rc<Cell<bool>>,
    pub minimap_status: Rc<RefCell<String>>,
    pub recipe_status: Rc<RefCell<String>>,
    pub layout_summary: Rc<Cell<crate::window::panel_layout::Summary>>,
    pub layout_store: crate::window::panel_layout::Store,
}
impl Context {
    pub fn diagnostic(path: PathBuf) -> Self {
        let layout_store = crate::window::panel_layout::Store::diagnostic(
            path.with_file_name("panel-layout.json"),
        );
        Self {
            preferences: Rc::new(Cell::new(Preferences::default())),
            connection: Rc::new(RefCell::new(Connection::default())),
            preferences_path: path,
            preferences_diagnostics: Rc::default(),
            config: None,
            diagnostic: true,
            diagnostics_ready: Rc::new(Cell::new(false)),
            minimap_status: Rc::new(RefCell::new(String::new())),
            recipe_status: Rc::new(RefCell::new(String::new())),
            layout_summary: Rc::new(Cell::new(Default::default())),
            layout_store,
        }
    }
}
#[derive(Clone, Copy)]
enum MessageKind {
    Confirmation,
    Error,
}

struct PreferencesWarning {
    title: &'static str,
    explanation: &'static str,
    close_label: &'static str,
    detail: String,
}

impl PreferencesWarning {
    fn load(detail: String) -> Self {
        Self {
            title: "Preferences unavailable",
            explanation: "The overlay will use default settings. You can try saving your preferences again in Settings.",
            close_label: "Continue",
            detail,
        }
    }

    fn save(detail: String) -> Self {
        Self {
            title: "Could not save settings",
            explanation: "Your edits are still in Settings. You can go back and try saving again.",
            close_label: "Back",
            detail,
        }
    }

    fn copy_text(&self) -> String {
        format!(
            "StarRupture Overlay {}\r\n{}\r\n{}",
            env!("OVERLAY_APP_VERSION"),
            self.title,
            self.detail
        )
    }
}

struct State {
    settings_message_kind: Cell<MessageKind>,
    heading_font: Cell<windows_sys::Win32::Graphics::Gdi::HFONT>,
    settings_font: Cell<windows_sys::Win32::Graphics::Gdi::HFONT>,
    section_font: Cell<windows_sys::Win32::Graphics::Gdi::HFONT>,
    settings_tooltips: Cell<HWND>,
    settings_page: Cell<usize>,
    pending_mode: Cell<Option<Mode>>,
    layout_draft: Cell<Option<crate::window::panel_layout::Preview>>,
    layout_drag: Cell<Option<layout_preview::Drag>>,
    layout_history: RefCell<Vec<layout_preview::Edit>>,
    layout_surface: RefCell<Option<crate::window::RenderSurface>>,
    updates: updates::Updates,
    cave_preview: cave_preview::Preview,
    notices_scroll_drag: Cell<Option<i32>>,
    disabled_modal_owner: Cell<bool>,
    notices_wheel_delta: Cell<i32>,
    settings_style: Option<settings_style::Style>,
    warning: RefCell<Option<PreferencesWarning>>,
    window: Cell<HWND>,
    owner: HWND,
    kind: u16,
    context: Context,
    initial_startup: Cell<bool>,
    startup_read: Cell<bool>,
    shortcut: Cell<desktop::ShortcutState>,
}
impl State {
    fn new(kind: u16, owner: HWND, context: Context) -> Box<Self> {
        Box::new(Self {
            settings_message_kind: Cell::new(MessageKind::Confirmation),
            heading_font: Cell::new(std::ptr::null_mut()),
            settings_font: Cell::new(std::ptr::null_mut()),
            section_font: Cell::new(std::ptr::null_mut()),
            settings_tooltips: Cell::new(std::ptr::null_mut()),
            settings_page: Cell::new(0),
            pending_mode: Cell::new(None),
            layout_draft: Cell::new(None),
            layout_drag: Cell::new(None),
            layout_history: RefCell::new(Vec::new()),
            layout_surface: RefCell::new(None),
            updates: updates::Updates::default(),
            cave_preview: cave_preview::Preview::default(),
            notices_scroll_drag: Cell::new(None),
            disabled_modal_owner: Cell::new(false),
            notices_wheel_delta: Cell::new(0),
            settings_style: matches!(kind, SETTINGS | ABOUT | NOTICES | PREFERENCES_WARNING)
                .then(|| settings_style::Style::new(kind)),
            warning: RefCell::new(None),
            window: Cell::new(std::ptr::null_mut()),
            owner,
            kind,
            context,
            initial_startup: Cell::new(false),
            startup_read: Cell::new(false),
            shortcut: Cell::new(desktop::ShortcutState::Missing),
        })
    }

    fn restore_modal_owner(&self) {
        if self.disabled_modal_owner.replace(false) {
            // SAFETY: The owned modal dialog and its owner run on the same UI thread.
            unsafe {
                if IsWindow(self.owner) != 0 {
                    EnableWindow(self.owner, 1);
                }
            }
        }
    }
}
impl Drop for State {
    fn drop(&mut self) {
        for font in [self.heading_font.get(), self.section_font.get(), self.settings_font.get()]
            .into_iter()
            .filter(|font| !font.is_null())
        {
            // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match
            // their lengths. Owned GDI objects are restored/deselected before deletion;
            // stock/system objects remain borrowed.
            unsafe {
                windows_sys::Win32::Graphics::Gdi::DeleteObject(font);
            }
        }
    }
}
pub(crate) fn show_preferences_warning(context: Context, detail: &str) -> Result<()> {
    let mut state = State::new(PREFERENCES_WARNING, std::ptr::null_mut(), context);
    state.warning.replace(Some(PreferencesWarning::load(detail.to_owned())));
    // SAFETY: DialogBoxParamW runs synchronously on this thread. The resource is in this module,
    // and the boxed State remains live until the modal dialog has finished destroying its HWND.
    let result = unsafe {
        DialogBoxParamW(
            GetModuleHandleW(std::ptr::null()),
            std::ptr::without_provenance(PREFERENCES_WARNING as usize),
            std::ptr::null_mut(),
            Some(procedure),
            std::ptr::from_mut(state.as_mut()) as isize,
        )
    };
    ensure!(
        result != -1,
        "Could not open preferences warning: {}",
        std::io::Error::last_os_error()
    );
    Ok(())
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
    pub fn open_notices(&mut self, owner: HWND) -> Result<()> {
        let Some(about) = self.windows.iter().find(|dialog| {
            dialog.0.kind == ABOUT && dialog.0.window.get() == owner && !owner.is_null()
        }) else {
            return Ok(());
        };
        self.open(NOTICES, owner, about.0.context.clone())
    }

    pub(crate) fn open_save_error(&mut self, owner: HWND) -> Result<()> {
        let Some(settings) = self.windows.iter().find(|dialog| {
            !owner.is_null() && dialog.0.kind == SETTINGS && dialog.0.window.get() == owner
        }) else {
            return Ok(());
        };
        let Some(warning) = settings.0.warning.take() else {
            return Ok(());
        };
        let context = settings.0.context.clone();
        let detail = warning.detail.clone();
        self.open_with_warning(PREFERENCES_WARNING, owner, context, Some(warning))
            .map_err(|error| error.context(detail))
    }

    pub fn open(&mut self, kind: u16, owner: HWND, context: Context) -> Result<()> {
        self.open_with_warning(kind, owner, context, None)
    }

    fn open_with_warning(
        &mut self,
        kind: u16,
        owner: HWND,
        context: Context,
        warning: Option<PreferencesWarning>,
    ) -> Result<()> {
        // SAFETY: The initialization structure has its exact cbSize and supported class flags;
        // Windows reads it synchronously and retains no pointer to the local value.
        unsafe {
            InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_LISTVIEW_CLASSES | ICC_HOTKEY_CLASS,
            });
        }
        self.prune();
        let existing = self.windows.iter().find(|dialog| {
            matches!((kind, dialog.0.kind), (ABOUT, NOTICES) | (SETTINGS, PREFERENCES_WARNING))
        });
        if let Some(dialog) =
            existing.or_else(|| self.windows.iter().find(|dialog| dialog.0.kind == kind))
        {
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
        let mut state = State::new(kind, owner, context);
        state.warning.replace(warning);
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
        if matches!(kind, NOTICES | PREFERENCES_WARNING) {
            // SAFETY: The owner belongs to this dialog manager and is on the current UI thread.
            let owner_was_enabled = unsafe { EnableWindow(owner, 0) } == 0;
            state.disabled_modal_owner.set(owner_was_enabled);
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
            if window.is_null() {
                return false;
            }
            if dialog.0.kind == SETTINGS
                && dialog.0.settings_page.get() == PANEL_LAYOUT_PAGE
                && message.message == WM_KEYDOWN
                && is_undo_key(message.wParam)
                // SAFETY: Check that the message targets this dialog or one of its controls.
                && (message.hwnd == window || unsafe { IsChild(window, message.hwnd) } != 0)
            {
                if message.lParam & KEY_WAS_DOWN == 0 && dialog.0.layout_drag.get().is_none() {
                    layout_preview::undo(&dialog.0);
                }
                return true;
            }
            if matches!(dialog.0.kind, SETTINGS | ABOUT | NOTICES | PREFERENCES_WARNING)
                && message.message == WM_SYSKEYDOWN
                && message.wParam == windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_F4 as usize
                && message.lParam & (1 << 29) != 0
            {
                // SAFETY: Restrict the native close request to this dialog and its children.
                let ours = message.hwnd == window || unsafe { IsChild(window, message.hwnd) } != 0;
                if ours {
                    // SAFETY: This sends the ordinary close message to the owned dialog.
                    unsafe { SendMessageW(window, WM_CLOSE, 0, 0) };
                    return true;
                }
            }
            // SAFETY: The owned dialog reads the supplied MSG synchronously.
            unsafe { IsDialogMessageW(window, message) != 0 }
        })
    }
    pub fn refresh_about(&self) {
        for dialog in &self.windows {
            if dialog.0.kind == ABOUT && !dialog.0.window.get().is_null() {
                refresh_about(&dialog.0);
            }
        }
    }
    pub fn refresh_layout_summary(&self) {
        for dialog in &self.windows {
            if dialog.0.kind == SETTINGS && !dialog.0.window.get().is_null() {
                refresh_panel_layout(&dialog.0);
            }
        }
    }

    pub fn refresh_recipe_status(&self) {
        for d in &self.windows {
            if d.0.kind == SETTINGS && !d.0.window.get().is_null() {
                text(d.0.window.get(), 154, &d.0.context.recipe_status.borrow());
                let window = d.0.window.get();
                let recipe = d.0.settings_page.get() == 3;
                // SAFETY: These Win32 queries use scalar values or borrowed handles, validate
                // native handle identity themselves, and neither dereference Rust memory nor
                // transfer ownership.
                let visible = unsafe { GetWindowLongPtrW(GetDlgItem(window, 154), GWL_STYLE) }
                    as u32
                    & WS_VISIBLE
                    != 0;
                if recipe && visible != !d.0.context.recipe_status.borrow().is_empty() {
                    refresh_settings_page(&d.0);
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
    settings_message(state, &error.to_string(), MessageKind::Error);
}
fn settings_message(state: &State, value: &str, kind: MessageKind) {
    state.settings_message_kind.set(kind);
    let window = state.window.get();
    text(window, SETTINGS_MESSAGE, value);
    // SAFETY: The visibility change targets the owned Settings message control.
    unsafe {
        ShowWindow(
            GetDlgItem(window, SETTINGS_MESSAGE),
            if value.is_empty() {
                SW_HIDE
            } else {
                SW_SHOWNA
            },
        );
    }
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
        format_version: state.context.preferences.get().format_version,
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
        check_updates_on_startup: checked(state.window.get(), updates::ON_STARTUP),
        check_updates_daily: checked(state.window.get(), updates::DAILY),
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
            landmarks: [209, 210, ZIPLINE_PILLAR, 212].map(|id| checked(state.window.get(), id)),
            show_zipline_routes: Some(checked(state.window.get(), ZIPLINE_ROUTES)),
            highlight_ridden_zipline: Some(checked(state.window.get(), ZIPLINE_HIGHLIGHT)),
            underground_caves: checked(state.window.get(), CAVE_TOGGLE),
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
                remember_guest_pins: checked(state.window.get(), REMEMBER_GUEST_PINS),
                key,
                modifiers,
                position: state.context.preferences.get().recipe_tracker.position,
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
    let changed = state.pending_mode.get().is_some()
        || checked_startup(state) != state.initial_startup.get()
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
fn init_settings_navigation(window: HWND) {
    let mut bounds = RECT::default();
    // SAFETY: The Settings window owns the list view. All messages are synchronous, and
    // Win32 copies the initialized column, item and group data before returning.
    unsafe {
        let navigation = GetDlgItem(window, SETTINGS_NAV);
        GetClientRect(navigation, &mut bounds);
        let column = LVCOLUMNW {
            mask: LVCF_WIDTH,
            cx: bounds.right - bounds.left - GetSystemMetrics(SM_CXVSCROLL),
            ..Default::default()
        };
        SendMessageW(navigation, LVM_INSERTCOLUMNW, 0, (&raw const column) as isize);
        SendMessageW(
            navigation,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as usize,
            (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize,
        );
        // The list view requires at least one item before it accepts any groups.
        for (index, &(_, _, label)) in SETTINGS_PAGES.iter().enumerate() {
            let mut label = desktop::wide(label);
            let item = LVITEMW {
                mask: LVIF_TEXT,
                iItem: index as i32,
                pszText: label.as_mut_ptr(),
                ..Default::default()
            };
            SendMessageW(navigation, LVM_INSERTITEMW, 0, (&raw const item) as isize);
        }
        for (index, label) in SETTINGS_GROUPS.into_iter().enumerate() {
            let mut label = desktop::wide(label);
            let group = LVGROUP {
                cbSize: std::mem::size_of::<LVGROUP>() as u32,
                mask: LVGF_HEADER | LVGF_GROUPID,
                pszHeader: label.as_mut_ptr(),
                iGroupId: index as i32,
                ..Default::default()
            };
            SendMessageW(navigation, LVM_INSERTGROUP, usize::MAX, (&raw const group) as isize);
        }
        for (index, &(_, group, _)) in SETTINGS_PAGES.iter().enumerate() {
            let item = LVITEMW {
                mask: LVIF_GROUPID,
                iItem: index as i32,
                iGroupId: group,
                ..Default::default()
            };
            SendMessageW(navigation, LVM_SETITEMW, 0, (&raw const item) as isize);
        }
        SendMessageW(navigation, LVM_ENABLEGROUPVIEW, 1, 0);
        let mut metrics = LVGROUPMETRICS {
            cbSize: size_of::<LVGROUPMETRICS>() as u32,
            mask: LVGMF_BORDERSIZE,
            ..Default::default()
        };
        SendMessageW(navigation, LVM_GETGROUPMETRICS, 0, (&raw mut metrics) as isize);
        metrics.Bottom = (8 * windows_sys::Win32::UI::HiDpi::GetDpiForWindow(window) + 48) / 96;
        SendMessageW(navigation, LVM_SETGROUPMETRICS, 0, (&raw const metrics) as isize);
    }
}

fn select_settings_page(window: HWND, page: usize) {
    let Some(index) = SETTINGS_PAGES.iter().position(|&(id, _, _)| id == page) else {
        return;
    };
    let item = LVITEMW {
        state: LVIS_SELECTED | LVIS_FOCUSED,
        stateMask: LVIS_SELECTED | LVIS_FOCUSED,
        ..Default::default()
    };
    // SAFETY: The owned list view reads the initialized item state synchronously.
    unsafe {
        SendDlgItemMessageW(
            window,
            SETTINGS_NAV,
            LVM_SETITEMSTATE,
            index,
            (&raw const item) as isize,
        );
    }
}

fn set_settings_icon(window: HWND) {
    // SAFETY: DPI is a scalar query on the live Settings HWND.
    let dpi = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(window) }.max(96) as i32;
    let side = (22 * dpi + 48) / 96;
    if let Ok(icon) = crate::icons::load(side, side) {
        // SAFETY: The static control borrows this LR_SHARED executable icon.
        unsafe { SendDlgItemMessageW(window, SETTINGS_ICON, STM_SETICON, icon as usize, 0) };
    }
}

fn settings_init(state: &State) {
    let window = state.window.get();
    // SAFETY: The captionless dialog copies its accessible title during this call.
    unsafe { SetWindowTextW(window, desktop::wide("StarRupture Overlay Settings").as_ptr()) };
    init_settings_navigation(window);
    // SAFETY: This dialog retains the stable State through destruction of its child controls.
    unsafe { layout_preview::install(state) };
    text(window, updates::INSTALLED, env!("OVERLAY_APP_VERSION"));
    state.updates.initialize(window);
    if let Some(style) = &state.settings_style {
        style.install(window);
    }
    state.settings_tooltips.set(setting_help::create(state));
    setting_help::theme(state);
    set_settings_icon(window);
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
        SendDlgItemMessageW(
            window,
            CAVE_TOGGLE,
            BM_SETCHECK,
            usize::from(values.minimap.underground_caves),
            0,
        );
        SendDlgItemMessageW(
            window,
            ZIPLINE_ROUTES,
            BM_SETCHECK,
            usize::from(values.minimap.zipline_routes_visible()),
            0,
        );
        SendDlgItemMessageW(
            window,
            ZIPLINE_HIGHLIGHT,
            BM_SETCHECK,
            usize::from(values.minimap.ridden_zipline_highlight()),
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
        for (id, enabled) in
            [209, 210, ZIPLINE_PILLAR, 212].into_iter().zip(values.minimap.landmarks)
        {
            SendDlgItemMessageW(window, id, BM_SETCHECK, usize::from(enabled), 0);
        }
        SendDlgItemMessageW(window, 180, BM_SETCHECK, usize::from(values.wave_enabled), 0);
        SendDlgItemMessageW(window, 191, BM_SETCHECK, usize::from(values.startup_notification), 0);
        SendDlgItemMessageW(
            window,
            updates::ON_STARTUP,
            BM_SETCHECK,
            usize::from(values.check_updates_on_startup),
            0,
        );
        SendDlgItemMessageW(
            window,
            updates::DAILY,
            BM_SETCHECK,
            usize::from(values.check_updates_daily),
            0,
        );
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
        SendDlgItemMessageW(
            window,
            REMEMBER_GUEST_PINS,
            BM_SETCHECK,
            usize::from(recipe.remember_guest_pins),
            0,
        );

        for label in ["75%", "100%", "125%", "150%"] {
            SendDlgItemMessageW(
                window,
                153,
                CB_ADDSTRING,
                0,
                desktop::wide(label).as_ptr() as isize,
            );
        }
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
        Ok(false)
    } else {
        desktop::StartupRegistration::read().map(|registration| registration.enabled())
    };
    match startup {
        Ok(enabled) => {
            state.initial_startup.set(enabled);
            state.startup_read.set(true);
            // SAFETY: These synchronous messages target owned UI controls/windows; scalar
            // parameters or initialized text/message buffers remain live until the call returns,
            // with no retained Rust pointers.
            unsafe {
                SendDlgItemMessageW(
                    window,
                    110,
                    BM_SETCHECK,
                    if enabled {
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
    select_settings_page(window, 0);
    refresh_settings_page(state);
    dirty(state);
}
const REMEMBER_GUEST_PINS: i32 = 239;
const RECIPE_FIELDS: [i32; 10] = [151, 153, 154, 157, 166, 168, 171, 172, 173, REMEMBER_GUEST_PINS];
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
fn current_layout_preview(state: &State) -> Option<crate::window::panel_layout::Preview> {
    let summary = state.context.layout_summary.get();
    match state.pending_mode.get() {
        Some(Mode::Left) => summary.presets[0],
        Some(Mode::Right) => summary.presets[1],
        Some(Mode::Custom) => state.layout_draft.get().or(summary.preview),
        None => summary.preview,
    }
}

fn refresh_panel_layout(state: &State) {
    let summary = state.context.layout_summary.get();
    let window = state.window.get();
    let pending = state.pending_mode.get();
    let choices = ["Left defaults", "Right defaults", "Custom"];
    let count = choices.len();
    let selected = match (pending, summary.label) {
        (Some(Mode::Left), _) => 0,
        (Some(Mode::Right), _) | (None, "Right") => 1,
        (Some(Mode::Custom), _) | (None, "Custom") => 2,
        _ => 0,
    };
    // SAFETY: These messages operate on the owned combo. The control copies each string.
    unsafe {
        let combo = GetDlgItem(window, LAYOUT_CHOICE);
        if SendMessageW(combo, CB_GETCOUNT, 0, 0) != count as isize {
            SendMessageW(combo, CB_RESETCONTENT, 0, 0);
            for label in &choices[..count] {
                SendMessageW(combo, CB_ADDSTRING, 0, desktop::wide(label).as_ptr() as isize);
            }
        }
        if SendMessageW(combo, CB_GETCURSEL, 0, 0) != selected as isize {
            SendMessageW(combo, CB_SETCURSEL, selected, 0);
        }
    }
    let preview_visible =
        state.settings_page.get() == PANEL_LAYOUT_PAGE && current_layout_preview(state).is_some();
    // SAFETY: Only this Settings dialog's owned layout preview is shown, hidden, or invalidated.
    unsafe {
        EnableWindow(
            GetDlgItem(window, LAYOUT_UNDO),
            i32::from(!state.layout_history.borrow().is_empty()),
        );
        let preview = GetDlgItem(window, LAYOUT_PREVIEW);
        ShowWindow(
            preview,
            if preview_visible {
                SW_SHOW
            } else {
                SW_HIDE
            },
        );
        if preview_visible {
            windows_sys::Win32::Graphics::Gdi::InvalidateRect(preview, std::ptr::null(), 0);
        }
    }
    text(
        window,
        168,
        if summary.shared_scale {
            "HUD scale"
        } else {
            "Scale"
        },
    );
    // SAFETY: The minimap size dropdown belongs to this settings dialog.
    unsafe { EnableWindow(GetDlgItem(window, 207), i32::from(!summary.shared_scale)) };
    text(
        window,
        206,
        if summary.shared_scale {
            "Size follows HUD scale"
        } else {
            "Size"
        },
    );
}

fn refresh_settings_page(state: &State) {
    recipe_enablement(state);
    let window = state.window.get();
    let page = state.settings_page.get();
    let groups = [
        vec![110, 111, 112, 113, 160, 161, 162, 164, 165, 191],
        [180, 170, 156, 194, WAVE_SELECT_ALL].into_iter().chain(WAVE_STAGE_FIELDS).collect(),
        vec![174, 192, 193, 175, 181, 182, 183, 184, 185, 186],
        std::iter::once(150).chain(RECIPE_FIELDS).collect(),
        vec![187, 188, 189, 190],
        (203..=215)
            .chain([223, 247, ZIPLINE_DISPLAY_HEADING, ZIPLINE_ROUTES, ZIPLINE_HIGHLIGHT])
            .chain(CAVE_TOGGLE..=253)
            .collect(),
        (216..=222).chain([224]).collect(),
        updates::FIELDS.to_vec(),
        vec![225, 226],
        vec![240, LAYOUT_CHOICE, 242, LAYOUT_UNDO],
    ];
    for (index, ids) in groups.into_iter().enumerate() {
        for id in ids {
            // SAFETY: Only owned child HWND visibility and enabled state change on the UI thread.
            unsafe {
                ShowWindow(
                    GetDlgItem(window, id),
                    if page == index {
                        SW_SHOW
                    } else {
                        SW_HIDE
                    },
                );
                if index == 4 && id != 187 {
                    EnableWindow(GetDlgItem(window, id), i32::from(checked(window, 187)));
                }
                if index == 1 && id != 180 {
                    let enabled = match id {
                        156 | 170 => {
                            checked(window, 180) || (checked(window, 225) && checked(window, 226))
                        }
                        _ => checked(window, 180),
                    };
                    EnableWindow(GetDlgItem(window, id), i32::from(enabled));
                }
                if index == BASE_ATTACK_PAGE && id == 226 {
                    EnableWindow(GetDlgItem(window, id), i32::from(checked(window, 225)));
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
    if page == 5 {
        state.cave_preview.request(state);
    }
    state.updates.refresh_visibility(state);
    refresh_panel_layout(state);
    text(window, 213, &state.context.minimap_status.borrow());
    let recipe = page == 3;
    let has_status = !state.context.recipe_status.borrow().is_empty();
    // SAFETY: This visibility change targets the owned recipe status control.
    unsafe {
        ShowWindow(
            GetDlgItem(window, 154),
            if recipe && has_status {
                SW_SHOW
            } else {
                SW_HIDE
            },
        );
        windows_sys::Win32::Graphics::Gdi::InvalidateRect(window, std::ptr::null(), 1);
    }
    setting_help::refresh_disabled(state);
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
        Some(desktop::StartupRegistration::read()?)
    };
    let changed = previous.as_ref().filter(|registration| registration.enabled() != desired);
    if let Some(registration) = changed {
        registration.set_enabled(desired, state.context.config.as_deref())?;
    }
    let save_preferences = || preferences::save(&state.context.preferences_path, preferences);
    let saved = match state.pending_mode.get() {
        Some(mode) => {
            state.context.layout_store.with_mode(mode, state.layout_draft.get(), save_preferences)
        }
        None => save_preferences(),
    };
    if let Err(error) = saved {
        let failure = preferences::Failure::from_error(&error);
        state.context.preferences_diagnostics.save.set(Some(failure));
        if let Some(registration) = changed
            && let Err(rollback) = registration.restore()
        {
            anyhow::bail!(
                "Could not save preferences: {error}. Could not restore startup registration: {rollback}"
            );
        }
        if failure.windows_code().is_some() {
            let detail = failure.detail(&error);
            return Err(error.context(detail));
        }
        return Err(error);
    }
    state.context.preferences.set(preferences);
    if let Some(mode) = state.pending_mode.get() {
        state.context.layout_summary.set(crate::window::panel_layout::Summary {
            label: mode.label(),
            shared_scale: mode != Mode::Custom || state.context.layout_summary.get().shared_scale,
            preview: current_layout_preview(state),
            ..state.context.layout_summary.get()
        });
    }
    Ok(())
}
const SUPPORTED_GAME: &str = "Update 3: Custom Game";
const SUPPORTED_GAME_VERSION: &str = "0.4.1 (build 131596)";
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
    text(window, ABOUT_PATH, connection.location());
    // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only scalar
    // enabled/theme/invalidation state is changed or queried, with no Rust pointer retained.
    unsafe {
        EnableWindow(GetDlgItem(window, 146), i32::from(state.context.diagnostics_ready.get()));
        windows_sys::Win32::Graphics::Gdi::InvalidateRect(
            GetDlgItem(window, 142),
            std::ptr::null(),
            1,
        );
    }
}
fn support_details(connection: &Connection, diagnostics: &preferences::Diagnostics) -> String {
    let mut details = format!(
        "StarRupture Overlay {}\r\nSource revision: {}\r\nConnection: {}\r\nSupported game: {} - {}\r\nWindows x64",
        env!("OVERLAY_APP_VERSION"),
        env!("OVERLAY_REVISION"),
        connection.label(),
        SUPPORTED_GAME,
        SUPPORTED_GAME_VERSION
    );
    diagnostics.append(&mut details);
    details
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
fn notices() -> String {
    include_str!("../../../LICENSE").replace("\r\n", "\n").replace('\n', "\r\n")
}

fn notice_url(id: i32) -> Option<&'static str> {
    match id {
        NOTICES_DEPENDENCIES => Some(concat!(
            "https://github.com/ahjephson/star-rupture-overlay/blob/",
            env!("OVERLAY_LICENCE_REF"),
            "/THIRD-PARTY-NOTICES.md"
        )),
        NOTICES_FONT => Some(concat!(
            "https://github.com/ahjephson/star-rupture-overlay/blob/",
            env!("OVERLAY_LICENCE_REF"),
            "/crates/wave-overlay/assets/fonts/OFL.txt"
        )),
        _ => None,
    }
}

/// # Safety
/// Windows must supply valid parameters for this dialog resource; WM_INITDIALOG receives the
/// stable State box, which its Dialog owner retains until HWND destruction finishes.
unsafe extern "system" fn procedure(window: HWND, message: u32, w: usize, l: isize) -> isize {
    if message == WM_MEASUREITEM && l != 0 && settings_style::is_combo(w as i32) {
        // SAFETY: Windows supplies a writable MEASUREITEMSTRUCT for this owner-drawn combo.
        let measure = unsafe { &mut *(l as *mut MEASUREITEMSTRUCT) };
        if measure.CtlType == ODT_COMBOBOX {
            settings_style::measure_combo(window, measure);
            return 1;
        }
    }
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
        if matches!(state.kind, SETTINGS | ABOUT | NOTICES | PREFERENCES_WARNING) {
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
                description.lfWeight = 600;
                {
                    description.lfFaceName = [0; 32];
                    let family = desktop::wide(desktop::panel::FONT_FAMILY);
                    description.lfFaceName[..family.len()].copy_from_slice(&family);
                    let mut body_description = description;
                    body_description.lfWeight = 400;
                    body_description.lfHeight = description.lfHeight * 10 / 9;
                    // SAFETY: GDI copies the initialized LOGFONT. Settings retains the face
                    // until Windows destroys all controls that borrow it.
                    let body = unsafe { CreateFontIndirectW(&body_description) };
                    if !body.is_null() {
                        state.settings_font.set(body);
                        // SAFETY: All siblings belong to the owned dialog. WM_SETFONT borrows
                        // the retained font and does not transfer its ownership.
                        unsafe {
                            let mut control = GetWindow(window, GW_CHILD);
                            while !control.is_null() {
                                SendMessageW(control, WM_SETFONT, body as usize, 0);
                                control = GetWindow(control, GW_HWNDNEXT);
                            }
                        }
                    }
                    let mut section_description = body_description;
                    section_description.lfHeight = description.lfHeight * 5 / 4;
                    section_description.lfWeight = 700;
                    // SAFETY: The initialized LOGFONT is borrowed for creation. The dialog
                    // retains ownership of the returned font until its controls are destroyed.
                    let section = unsafe { CreateFontIndirectW(&section_description) };
                    if !section.is_null() {
                        state.section_font.set(section);
                        let headings = if state.kind == SETTINGS {
                            &SETTINGS_SECTION_HEADINGS[..]
                        } else {
                            &[121]
                        };
                        for &id in headings {
                            // SAFETY: The owned static control borrows the retained dialog font.
                            unsafe {
                                SendDlgItemMessageW(window, id, WM_SETFONT, section as usize, 0)
                            };
                        }
                    }
                }
                description.lfHeight = description.lfHeight * 17 / 9;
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
                        if state.kind == SETTINGS {
                            SendDlgItemMessageW(
                                window,
                                SETTINGS_PAGE_HEADING,
                                WM_SETFONT,
                                heading as usize,
                                1,
                            );
                        }
                    }
                }
            }
        }
        match state.kind {
            SETTINGS => settings_init(state),
            ABOUT => {
                // SAFETY: The captionless window copies the accessible title during this call.
                unsafe {
                    SetWindowTextW(window, desktop::wide("About StarRupture Overlay").as_ptr())
                };
                if let Some(style) = &state.settings_style {
                    style.install(window);
                }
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
            PREFERENCES_WARNING => {
                if let Some(style) = &state.settings_style {
                    style.install(window);
                }
                if let Some(warning) = state.warning.borrow().as_ref() {
                    // SAFETY: The window copies its accessible title during this synchronous call.
                    unsafe { SetWindowTextW(window, desktop::wide(warning.title).as_ptr()) };
                    text(window, 140, warning.title);
                    text(window, PREFERENCES_WARNING_EXPLANATION, warning.explanation);
                    text(window, PREFERENCES_WARNING_DETAIL, &warning.detail);
                    text(window, IDCANCEL, warning.close_label);
                }
            }
            NOTICES => {
                // SAFETY: The captionless window copies the accessible title during this call.
                unsafe { SetWindowTextW(window, desktop::wide("Licence notices").as_ptr()) };
                notices_scroll::install(state);
                if let Some(style) = &state.settings_style {
                    style.install(window);
                }
                text(window, NOTICES_TEXT, &notices());
            }
            _ => {}
        }
        if matches!(state.kind, ABOUT | NOTICES | PREFERENCES_WARNING) {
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
        WM_NCHITTEST if matches!(state.kind, SETTINGS | ABOUT | NOTICES | PREFERENCES_WARNING) => {
            use windows_sys::Win32::Graphics::Gdi::{PtInRect, ScreenToClient};
            let mut point = POINT {
                x: l as i16 as i32,
                y: (l >> 16) as i16 as i32,
            };
            let mut close = RECT::default();
            let mut header = RECT {
                bottom: settings_style::HEADER_BOTTOM,
                ..Default::default()
            };
            // SAFETY: The initialized buffers are used synchronously with the dialog and Close button.
            unsafe {
                GetWindowRect(GetDlgItem(window, SETTINGS_CLOSE), &mut close);
                let on_close = PtInRect(&close, point) != 0;
                ScreenToClient(window, &mut point);
                MapDialogRect(window, &mut header);
                if !on_close && (0..header.bottom).contains(&point.y) {
                    SetWindowLongPtrW(window, DWLP_MSGRESULT as i32, HTCAPTION as isize);
                    return 1;
                }
            }
            0
        }
        WM_MOUSEWHEEL if state.kind == NOTICES => {
            // SAFETY: The dialog and its edit belong to the same UI thread.
            unsafe { SendDlgItemMessageW(window, NOTICES_TEXT, message, w, l) };
            1
        }
        WM_TIMER if state.kind == SETTINGS && w == cave_preview::TIMER => {
            state.cave_preview.poll(window);
            1
        }
        WM_TIMER if state.kind == SETTINGS && w == updates::TIMER => {
            state.updates.poll(state);
            1
        }
        WM_SIZE if let Some(style) = &state.settings_style => {
            style.update_region(window);
            0
        }
        WM_DPICHANGED if state.kind == SETTINGS => {
            set_settings_icon(window);
            0
        }
        WM_ERASEBKGND
            if w != 0
                && let Some(style) = &state.settings_style =>
        {
            i32::from(style.background(window, w as _, state.settings_page.get())) as isize
        }
        WM_SYSCOLORCHANGE | WM_SETTINGCHANGE | WM_THEMECHANGED
            if let Some(style) = &state.settings_style =>
        {
            style.refresh(window);
            setting_help::theme(state);
            0
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX
            if w != 0
                && l != 0
                && let Some(style) = &state.settings_style =>
        {
            style.control_colour(message, w as _, l as HWND, state.settings_message_kind.get())
                as isize
        }
        WM_NOTIFY if state.kind == SETTINGS && l != 0 => {
            // SAFETY: For WM_NOTIFY, nonzero lParam points to the notification header for this
            // synchronous callback; only the header is read.
            let notice = unsafe { &*(l as *const NMHDR) };
            if notice.idFrom == SETTINGS_NAV as usize
                && notice.code == NM_CUSTOMDRAW
                && let Some(style) = &state.settings_style
            {
                // SAFETY: The list view supplied a synchronous custom-draw notification.
                let draw = unsafe { &*(l as *const NMLVCUSTOMDRAW) };
                let result = style.draw_navigation(draw, state.settings_page.get());
                // SAFETY: This is the Settings dialog on its own UI thread. WM_NOTIFY requires
                // setting its message result before returning TRUE from the dialog procedure.
                unsafe { SetWindowLongPtrW(window, DWLP_MSGRESULT as i32, result as isize) };
                return 1;
            }
            if notice.idFrom == SETTINGS_NAV as usize && notice.code == LVN_ITEMCHANGED {
                // SAFETY: This list-view notification carries an NMLISTVIEW for the duration
                // of the callback. The header was checked before reading its item fields.
                let change = unsafe { &*(l as *const NMLISTVIEW) };
                if change.uChanged & LVIF_STATE != 0
                    && change.uNewState & LVIS_SELECTED != 0
                    && change.uOldState & LVIS_SELECTED == 0
                    && let Some(&(page, _, label)) = SETTINGS_PAGES.get(change.iItem as usize)
                {
                    state.settings_page.set(page);
                    text(window, SETTINGS_PAGE_HEADING, label);
                    refresh_settings_page(state);
                }
            }
            0
        }
        WM_DRAWITEM
            if l != 0
                && settings_style::is_combo(w as i32)
                && let Some(style) = &state.settings_style =>
        {
            // SAFETY: Windows lends the corresponding DRAWITEMSTRUCT during the callback.
            let draw = unsafe { &*(l as *const DRAWITEMSTRUCT) };
            if draw.CtlType == ODT_COMBOBOX {
                style.draw_combo_item(draw);
                return 1;
            }
            0
        }
        WM_DRAWITEM
            if state.kind == SETTINGS
                && matches!(w as i32, cave_preview::NORMAL | cave_preview::DEPLETED)
                && l != 0 =>
        {
            // SAFETY: The dedicated owner-draw control supplies a live DRAWITEMSTRUCT.
            state.cave_preview.draw(unsafe { &*(l as *const DRAWITEMSTRUCT) });
            1
        }
        WM_DRAWITEM if state.kind == SETTINGS && w == LAYOUT_PREVIEW as usize && l != 0 => {
            // SAFETY: The dedicated owner-draw control supplies a live DRAWITEMSTRUCT.
            let item = unsafe { &*(l as *const DRAWITEMSTRUCT) };
            if let Some(preview) = current_layout_preview(state) {
                layout_preview::draw(state, item, preview);
            }
            1
        }
        WM_DRAWITEM if w == 142 && l != 0 => {
            // SAFETY: This owner-draw message supplies the matching live native structure; the
            // callback only borrows it for the duration of message handling.
            let item = unsafe { &*(l as *const DRAWITEMSTRUCT) };
            use windows_sys::Win32::Graphics::Gdi::*;
            // SAFETY: The owner-draw notification supplies the borrowed DC. Restore both
            // the selected font and the DC's drawing colours before returning.
            unsafe {
                let saved = SaveDC(item.hDC);
                if saved != 0 {
                    let font = SendDlgItemMessageW(window, 121, WM_GETFONT, 0, 0) as HFONT;
                    if !font.is_null() {
                        SelectObject(item.hDC, font);
                    }
                    let background = if state.settings_style.as_ref().is_some_and(|s| s.is_dark()) {
                        desktop::panel::BODY
                    } else {
                        GetSysColor(COLOR_3DFACE)
                    };
                    desktop::panel::fill(item.hDC, &item.rcItem, background);
                    crate::status::draw_dot(
                        item.hDC,
                        item.rcItem,
                        state.context.connection.borrow().indicator_colour(),
                        windows_sys::Win32::UI::HiDpi::GetDpiForWindow(window).max(96),
                        background,
                    );
                    RestoreDC(item.hDC, saved);
                }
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
            if id == IDCANCEL && state.kind == PREFERENCES_WARNING && state.owner.is_null() {
                // SAFETY: This HWND was created by DialogBoxParamW on the current UI thread.
                unsafe { EndDialog(window, IDCANCEL as isize) };
                return 1;
            }
            if id == IDCANCEL {
                state.restore_modal_owner();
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
                    110
                    | 111
                    | 150
                    | 151
                    | 153
                    | 156
                    | 157
                    | REMEMBER_GUEST_PINS
                    | 174
                    | 180
                    | 181
                    | 183
                    | 185
                    | 187
                    | 189
                    | 191
                    | 193
                    | 204
                    | 205
                    | 207
                    | 209
                    | 210
                    | ZIPLINE_PILLAR
                    | ZIPLINE_ROUTES
                    | ZIPLINE_HIGHLIGHT
                    | 212
                    | 215
                    | 216
                    | 223
                    | CAVE_TOGGLE
                    | 218
                    | 220
                    | 221
                    | 224
                    | 225
                    | 226
                    | updates::ON_STARTUP
                    | updates::DAILY,
                ) if notification == BN_CLICKED
                    || notification == CBN_SELCHANGE
                    || notification == EN_CHANGE =>
                {
                    if matches!(id, 150 | 174 | 180 | 181 | 187 | 216 | 225 | 226) {
                        refresh_settings_page(state);
                    }
                    dirty(state);
                }
                (SETTINGS, LAYOUT_CHOICE) if notification == CBN_SELCHANGE => {
                    // SAFETY: A scalar query of this dialog's owned dropdown.
                    let choice =
                        unsafe { SendDlgItemMessageW(window, LAYOUT_CHOICE, CB_GETCURSEL, 0, 0) };
                    let saved = state.context.layout_summary.get().label;
                    let previous = layout_preview::Edit::current(state);
                    state.pending_mode.set(match choice {
                        0 if saved != "Left" => Some(Mode::Left),
                        1 if saved != "Right" => Some(Mode::Right),
                        2 if saved != "Custom" || state.layout_draft.get().is_some() => {
                            Some(Mode::Custom)
                        }
                        _ => None,
                    });
                    previous.record_change(state);
                    refresh_panel_layout(state);
                    dirty(state);
                }
                (SETTINGS, LAYOUT_UNDO) if notification == BN_CLICKED => {
                    layout_preview::undo(state);
                }
                (SETTINGS, updates::CHECK) if !state.context.diagnostic => {
                    state.updates.start(state);
                }
                (SETTINGS, updates::RELEASE) if !state.context.diagnostic => {
                    state.updates.act(state);
                }
                (SETTINGS | ABOUT | NOTICES | PREFERENCES_WARNING, SETTINGS_CLOSE) => {
                    // SAFETY: The native Close button uses the dialog's usual cancellation path.
                    unsafe { SendMessageW(window, WM_CLOSE, 0, 0) };
                }
                (SETTINGS, IDOK) => match save_settings(state) {
                    // SAFETY: Only this UI/fixture owner destroys its HWND; boxed callback state
                    // remains alive until DestroyWindow completes, and stale handles are validated
                    // by Win32.
                    Ok(()) => unsafe {
                        DestroyWindow(window);
                    },
                    Err(value) => {
                        let detail = value.to_string();
                        state.warning.replace(Some(PreferencesWarning::save(detail.clone())));
                        if !state.context.diagnostic {
                            // SAFETY: The application receives only the scalar HWND of Settings.
                            // It validates the handle before opening the owned warning.
                            let posted = unsafe {
                                PostMessageW(state.owner, OPEN_SETTINGS_ERROR, window as usize, 0)
                            };
                            if posted == 0 {
                                error(state, detail);
                            }
                        }
                    }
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
                                MessageKind::Confirmation,
                            );
                        }
                        Err(value) => error(state, value),
                    }
                }
                (PREFERENCES_WARNING, PREFERENCES_WARNING_COPY)
                    if notification == BN_CLICKED && !state.context.diagnostic =>
                {
                    let copied = state
                        .warning
                        .borrow()
                        .as_ref()
                        .is_some_and(|warning| clipboard(window, &warning.copy_text()).is_ok());
                    let (message, kind) = if copied {
                        ("Error copied", MessageKind::Confirmation)
                    } else {
                        ("Could not copy error", MessageKind::Error)
                    };
                    state.settings_message_kind.set(kind);
                    text(window, PREFERENCES_WARNING_FEEDBACK, message);
                }
                (NOTICES, NOTICES_DEPENDENCIES | NOTICES_FONT)
                    if notification == BN_CLICKED && !state.context.diagnostic =>
                {
                    if let Some(target) = notice_url(id)
                        && let Err(value) = desktop::open(window, target)
                    {
                        // SAFETY: Windows borrows both NUL-terminated strings only for this call.
                        unsafe {
                            MessageBoxW(
                                window,
                                desktop::wide(value.to_string()).as_ptr(),
                                desktop::wide("Licence notices").as_ptr(),
                                MB_OK | MB_ICONERROR,
                            );
                        }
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
                    PostMessageW(state.owner, OPEN_NOTICES, window as usize, 0);
                },
                // SAFETY: Only a dialog handle and command cross the queued message boundary.
                (ABOUT, 146) if state.context.diagnostics_ready.get() => unsafe {
                    PostMessageW(state.owner, SAVE_DIAGNOSTICS, window as usize, 0);
                },
                (ABOUT, 128) => {
                    let details = support_details(
                        &state.context.connection.borrow(),
                        &state.context.preferences_diagnostics,
                    );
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
        WM_CLOSE if state.kind == PREFERENCES_WARNING && state.owner.is_null() => {
            // SAFETY: This HWND was created by DialogBoxParamW on the current UI thread.
            unsafe { EndDialog(window, IDCANCEL as isize) };
            1
        }
        WM_CLOSE => {
            state.restore_modal_owner();
            // SAFETY: Only this UI/fixture owner destroys its HWND; boxed callback state remains
            // alive until DestroyWindow completes, and stale handles are validated by Win32.
            unsafe {
                DestroyWindow(window);
            }
            1
        }
        WM_NCDESTROY => {
            state.restore_modal_owner();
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
            details: Default::default(),
            executable: r"D:\Private user\Game.exe".into(),
            supported: true,
        });
        let diagnostics = preferences::Diagnostics::default();
        let error = anyhow::Error::new(std::io::Error::from_raw_os_error(5))
            .context(r"D:\Private user\preferences.json");
        diagnostics.save.set(Some(preferences::Failure::from_error(&error)));
        let text = support_details(&connection, &diagnostics);
        assert!(text.contains("Windows error 5"));
        assert!(!text.contains("Private user"));
        assert!(!text.contains("987654"));
        assert!(!text.contains("123456"));
        assert!(text.contains(SUPPORTED_GAME));
        assert!(text.contains(SUPPORTED_GAME_VERSION));
    }
}
