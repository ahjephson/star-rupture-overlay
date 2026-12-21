//! Owns the native window, GDI rendering and tray controls on the UI thread.
//!
//! Win32 handles and the boxed App remain alive through the message loop. The
//! reader only publishes locked data and posts a notification; it never touches
//! GDI resources. Shutdown cancels and joins it before the shared state drops.
use crate::{
    connection::Connection,
    dialogs::{self, Dialogs},
    preferences::{self, GameExit, Preferences},
};
use starrupture_observation_model::shutdown::StopSignal;
mod diagnostics;
pub(crate) mod panel_layout;
mod raid;
mod render;
mod support;
pub(crate) use render::{RenderSurface, panel_points as hud_panel_points};
mod runtime;
mod startup;

use diagnostics::{self_test, window_events_self_test, window_self_test};
use render::{LayerRenderer, STAGE_TOP_PADDING, panel_points};
use starrupture_observation_model::observation::{Observation, PauseState};
use starrupture_observation_model::wave::{HudFrame, HudPresenter, style, waves_stopped};
use starrupture_wave_core::{config::Config, formatting::now_ms};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    mem::size_of,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{
        LibraryLoader::GetModuleHandleW,
        Threading::{CreateMutexW, GetCurrentProcessId},
    },
    UI::{HiDpi::*, Shell::*, WindowsAndMessaging::*},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const TRAY: u32 = WM_APP + 1;
const READING_READY: u32 = WM_APP + 2;
const COMPASS_READY: u32 = WM_APP + 40;
const COMPASS_TIMER: usize = 2;
const FOCUS_RESTORE_TIMER: usize = 3;
const FOCUS_RESTORE_INTERVAL_MS: u32 = 12;
const FOCUS_RESTORE_DURATION: Duration = Duration::from_millis(180);
const LAUNCH_GAME: u32 = WM_APP + 10;
pub(crate) const MAX_HUD_COLUMN_WIDTH: i32 = 432;
pub(crate) const HUD_BORDER_RGB: [u8; 3] = [220, 222, 218];
pub(crate) const HUD_BORDER_BGRA: [u8; 4] = {
    let [red, green, blue] = HUD_BORDER_RGB;
    [blue, green, red, 255]
};

pub(crate) fn hud_edge_inset(width: i32) -> i32 {
    (width as f64 * 0.003).round() as i32
}

fn pause_menu_layout(pause: Option<&PauseState>, previous: bool) -> bool {
    pause.map_or(previous, |p| p.menu_open)
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn rgb(c: [u8; 3]) -> u32 {
    u32::from(c[0]) | (u32::from(c[1]) << 8) | (u32::from(c[2]) << 16)
}
struct Reading {
    compass: Option<starrupture_observation_model::compass::Sample>,
    minimap_sample: Option<starrupture_observation_model::compass::Sample>,
    minimap_session: u64,
    raid_reading: Option<starrupture_observation_model::overlay_stream::RaidReading>,
    raid: Option<starrupture_observation_model::raid::Sample>,
    navigation: Arc<starrupture_observation_model::compass::Control>,
    no_world: bool,
    gameplay_ready: bool,
    value: Option<Box<Observation>>,
    menu: Option<(bool, u64)>,
    process: u32,
    connection: Connection,
}
struct App {
    runtime: Option<runtime::Runtime>,
    panel_layout: panel_layout::Layout,
    panel_status: Option<support::PanelStatus>,
    compass: crate::compass::Panel,
    raid: Option<raid::Row>,
    wave_height: Option<i32>,
    focus_restore_until: Option<Instant>,
    codex: crate::codex::Panel,
    recipe: crate::recipe_tracker::Panel,
    dialogs: Dialogs,
    dialog_context: dialogs::Context,
    closed_sessions: u64,
    launch: crate::connection::Launch,
    tray_status: String,
    startup: startup::Startup,
    shared: Arc<Mutex<Reading>>,
    stop: Arc<StopSignal>,
    frame: HudFrame,
    presenter: HudPresenter,
    renderer: LayerRenderer,
    preview: Option<String>,
    hidden: bool,
    countdown_eligible: bool,
    pause_position: bool,
    game: HWND,
}
impl App {
    fn can_edit_layout(&self) -> bool {
        !self.hidden && !self.game.is_null() && !self.panel_layout.editing()
    }

    fn layout_shortcut_allowed(&self) -> bool {
        self.can_edit_layout()
            && self.preview.is_none()
            && !self.dialog_context.diagnostic
            && crate::compass::focused(self.game)
            && panel_layout::shortcut_available(self.dialog_context.preferences.get())
    }

    fn publish_layout_summary(&self) {
        let summary =
            self.panel_layout.summary(self.dialog_context.preferences.get(), &self.recipe);
        if self.dialog_context.layout_summary.replace(summary) != summary {
            self.dialogs.refresh_layout_summary();
        }
    }

    fn sync_layout_shortcut(&mut self, owner: HWND) {
        self.panel_layout.sync_shortcut(owner, self.layout_shortcut_allowed());
    }
}

/// # Safety
/// The window user data must point to a live, uniquely borrowed `App`. Callers
/// must preserve exclusive access across synchronous native calls and message
/// dispatch, and must not retain the reference beyond the window/state lifetime.
unsafe fn app(window: HWND) -> Option<&'static mut App> {
    // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
    // identity themselves, and neither dereference Rust memory nor transfer ownership.
    let p = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *mut App;
    if p.is_null() {
        None
    } else {
        // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread
        // access obeys app()'s exclusive-borrow contract and does not let the reference escape.
        Some(unsafe { &mut *p })
    }
}
/// # Safety
/// EnumWindows must call this synchronously with param pointing to a live mutable (u32, HWND)
/// tuple; the tuple must not be borrowed elsewhere during enumeration.
unsafe extern "system" fn find_game(window: HWND, param: isize) -> i32 {
    // SAFETY: EnumWindows invokes this callback synchronously with the pointer to the caller's live
    // mutable (pid, HWND) tuple; no reference is retained.
    let tuple = unsafe { &mut *(param as *mut (u32, HWND)) };
    let mut pid = 0;
    // SAFETY: Win32 validates the borrowed handle where required; every output points to an
    // initialized local struct or bounded writable slice that stays live for the synchronous query.
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
    // identity themselves, and neither dereference Rust memory nor transfer ownership.
    if pid == tuple.0 && unsafe { IsWindowVisible(window) } != 0 {
        let mut name = [0u16; 64];
        // SAFETY: Win32 validates the borrowed handle where required; every output points to an
        // initialized local struct or bounded writable slice that stays live for the synchronous
        // query.
        let n = unsafe { GetClassNameW(window, name.as_mut_ptr(), 64) };
        if n > 0 && String::from_utf16_lossy(&name[..n as usize]) == "UnrealWindow" {
            tuple.1 = window;
            return 0;
        }
    }
    1
}
fn preview(phase: &str) -> HudFrame {
    let (stage, colour) = match phase {
        "waiting-hours" => style("waiting"),
        "FadeoutEarly" => ("INCINERATING", [0xff, 0x71, 0x69]),
        "FadeoutCooling" => ("COOLING", [0xff, 0xaa, 0x66]),
        _ => style(phase),
    };
    HudFrame {
        stage,
        colour,
        next_label: if phase == "waiting" || phase == "waiting-hours" || phase == "PreWave" {
            "Rupture in"
        } else {
            "Next stage in"
        },
        countdown: if phase == "waiting-hours" {
            "1:20:00".into()
        } else if stage == "UNAVAILABLE" {
            "--:--".into()
        } else {
            "12:34".into()
        },
    }
}
/// # Safety
/// window must be the live overlay HWND with boxed App user data; the caller must provide
/// exclusive App access for this UI-thread operation.
unsafe fn tick(window: HWND) {
    // Release App borrows before any operation that can dispatch another message.
    // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread access
    // obeys app()'s exclusive-borrow contract and does not let the reference escape.
    unsafe { update_connection(window) };
    // SAFETY: This timer owns exclusive UI-thread access to its retained App.
    if let Some(a) = unsafe { app(window) }
        && let Some(mut runtime) = a.runtime.take()
    {
        let ready = runtime.sync(a, window);
        a.runtime = Some(runtime);
        if !ready {
            a.panel_layout.sync_shortcut(window, false);
            a.recipe.suspend();
            a.codex.close();
            a.compass.hide();
            a.raid = None;
            a.countdown_eligible = false;
            // SAFETY: Only the owned overlay window is hidden; no Rust borrow crosses dispatch.
            unsafe {
                ShowWindow(window, SW_HIDE);
            }
            return;
        }
    }
    // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread access
    // obeys app()'s exclusive-borrow contract and does not let the reference escape.
    let Some(a) = (unsafe { app(window) }) else {
        return;
    };
    let (frame, pid, wave_available, gameplay_ready, raid) = if let Some(phase) = &a.preview {
        (preview(phase), 0, true, true, None)
    } else {
        let r = a.shared.lock().unwrap_or_else(|e| e.into_inner());
        let paused = match r.menu {
            Some((menu, at)) if (now_ms().max(0) as u64).saturating_sub(at) <= 500 => menu,
            Some(_) => a.pause_position,
            None => pause_menu_layout(r.value.as_ref().map(|v| &v.pause), a.pause_position),
        };
        if paused != a.pause_position {
            a.pause_position = paused;
            eprintln!(
                "Overlay layout: {}",
                if paused {
                    "paused"
                } else {
                    "gameplay"
                }
            );
        }
        (
            a.presenter.update_with_format(
                r.value.as_deref(),
                now_ms().max(0) as u64,
                5000,
                a.dialog_context.preferences.get().countdown_format,
            ),
            match r.connection.status {
                crate::connection::GameStatus::FeaturesDisabled {
                    pid,
                    ..
                } => pid,
                _ => r.process,
            },
            r.value.is_some() && !waves_stopped(r.value.as_deref(), now_ms().max(0) as u64, 5000),
            r.gameplay_ready && !r.no_world,
            r.raid.filter(|sample| sample.valid(now_ms().max(0) as u64)).map(|s| s.status),
        )
    };
    if a.frame != frame {
        a.frame = frame;
        // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only
        // scalar enabled/theme/invalidation state is changed or queried, with no Rust pointer
        // retained.
        unsafe { InvalidateRect(window, std::ptr::null(), 0) };
    }
    if a.preview.is_some() {
        if !a.hidden {
            // SAFETY: The UI thread uses owned overlay/menu HWNDs and borrowed comparison handles;
            // native position/style values are scalar, and referenced menu/state objects remain
            // alive through synchronous dispatch.
            unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
        }
        return;
    }
    let mut found = (pid, std::ptr::null_mut());
    if pid != 0 {
        // SAFETY: The callback has the Win32 ABI; its context points to the live mutable result
        // tuple for this synchronous enumeration and is not retained.
        unsafe { EnumWindows(Some(find_game), (&mut found as *mut (u32, HWND)) as isize) };
    }
    a.game = found.1;
    a.panel_layout.observe(a.game, !a.hidden && !a.game.is_null());
    a.publish_layout_summary();
    a.sync_layout_shortcut(window);
    // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
    // identity themselves, and neither dereference Rust memory nor transfer ownership.
    let visible = gameplay_ready
        && !a.hidden
        && !a.panel_layout.editing()
        && !a.game.is_null()
        && unsafe { IsIconic(a.game) } == 0;
    if !gameplay_ready {
        a.codex.close();
        a.compass.hide();
    }
    a.recipe.tick(
        window,
        a.game,
        visible,
        a.dialog_context.preferences.get().recipe_tracker,
        pid,
        crate::recipe_tracker::Presentation {
            pause: a.pause_position,
            compact_on_pause: a.panel_layout.uses_pause_layout(a.dialog_context.preferences.get()),
            modal: a.codex.backdrop(),
            codex_window: a.codex.window_handle(),
            codex: a.codex.pin_context(),
            link_items: a.dialog_context.preferences.get().codex_enabled,
            minimap_size: a.dialog_context.preferences.get().minimap.size,
            placement: a.panel_layout.placement(panel_layout::Panel::Pins),
        },
    );
    *a.dialog_context.recipe_status.borrow_mut() = a.recipe.status.clone();
    a.dialogs.refresh_recipe_status();
    let preferences = a.dialog_context.preferences.get();
    a.countdown_eligible = visible
        && wave_available
        && preferences.wave_enabled
        && preferences.wave_stages.shows(a.frame.stage);
    let raid = raid
        .filter(|_| visible && preferences.raid_enabled)
        .map(|status| raid::row(status, preferences.raid_estimate, preferences.countdown_format));
    let fresh_raid = a.raid != raid;
    a.raid = raid;
    if visible && crate::compass::focused(a.game) && crate::compass::gameplay_cursor() {
        support::remember(a);
    }
    if !a.countdown_eligible && a.raid.is_none() {
        // SAFETY: The UI thread uses owned overlay/menu HWNDs and borrowed comparison handles;
        // native position/style values are scalar, and referenced menu/state objects remain alive
        // through synchronous dispatch.
        unsafe { ShowWindow(window, SW_HIDE) };
        return;
    }
    let mut rect = RECT::default();
    // SAFETY: Win32 validates the borrowed handle where required; every output points to an
    // initialized local struct or bounded writable slice that stays live for the synchronous query.
    if unsafe { GetClientRect(a.game, &mut rect) } == 0 {
        a.raid = None;
        a.countdown_eligible = false;
        // SAFETY: The UI thread uses owned overlay/menu HWNDs and borrowed comparison handles;
        // native position/style values are scalar, and referenced menu/state objects remain alive
        // through synchronous dispatch.
        unsafe { ShowWindow(window, SW_HIDE) };
        return;
    }
    let mut origin = POINT {
        x: 0,
        y: 0,
    };
    // SAFETY: Win32 validates the borrowed handle where required; every output points to an
    // initialized local struct or bounded writable slice that stays live for the synchronous query.
    unsafe { ClientToScreen(a.game, &mut origin) };
    let w = rect.right.max(1);
    let h = rect.bottom.max(1);
    let placement = a.panel_layout.placement(panel_layout::Panel::Timer);
    let pause_layout = a.pause_position && a.panel_layout.uses_pause_layout(preferences);
    let [width, height] = panel_layout::timer_size(
        [w, h],
        Preferences {
            recipe_tracker: placement.recipe_settings(preferences.recipe_tracker),
            ..preferences
        },
        pause_layout,
        a.countdown_eligible,
        a.raid.is_some(),
    );
    let base_height = panel_layout::wave_height(h);
    let wave_height = a.countdown_eligible.then_some(base_height);
    let sections_changed = a.wave_height != wave_height || fresh_raid;
    a.wave_height = wave_height;
    let mut current = RECT::default();
    // SAFETY: The owned timer HWND accepts this bounded writable RECT.
    unsafe { GetWindowRect(window, &mut current) };
    let resized = current.right - current.left != width || current.bottom - current.top != height;
    // SAFETY: This queries the owned timer window by handle.
    let was_visible = unsafe { IsWindowVisible(window) } != 0;
    let gap = hud_edge_inset(w);
    let default = [
        gap,
        gap + if pause_layout {
            (f64::from(h) * (80.0 / 1440.0)).round() as i32
        } else {
            0
        },
    ];
    let offset = panel_layout::clamp(
        placement.position.unwrap_or_else(|| placement.automatic_origin(default, width, w)),
        [width, height],
        [w, h],
    );
    let x = origin.x + offset[0];
    let y = origin.y + offset[1];
    if current.left != x || current.top != y || resized || !was_visible {
        // SAFETY: The UI thread owns the overlay HWND and only supplies scalar position values.
        unsafe {
            SetWindowPos(
                window,
                std::ptr::null_mut(),
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        };
    }
    crate::stacking::follow_hud(window, a.game, a.codex.backdrop());
    // Invalidate after showing the panel so a resize repaints even when the countdown is paused.
    if sections_changed || resized || !was_visible {
        // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only
        // scalar enabled/theme/invalidation state is changed or queried, with no Rust pointer
        // retained.
        unsafe { InvalidateRect(window, std::ptr::null(), 0) };
    }
}
/// # Safety
/// window must retain the boxed App on its owning UI thread; no other App borrow may be live
/// when this function retrieves it.
unsafe fn update_connection(window: HWND) {
    // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread access
    // obeys app()'s exclusive-borrow contract and does not let the reference escape.
    let Some(a) = (unsafe { app(window) }) else {
        return;
    };
    if a.preview.is_some() {
        return;
    }
    let (changed, diagnostics_ready) = {
        let reading = a.shared.lock().unwrap_or_else(|error| error.into_inner());
        let mut previous = a.dialog_context.connection.borrow_mut();
        let changed = *previous != reading.connection;
        if changed {
            *previous = reading.connection.clone();
        }
        (changed, support::available(a, &reading))
    };
    let diagnostics_changed =
        a.dialog_context.diagnostics_ready.replace(diagnostics_ready) != diagnostics_ready;
    if changed || diagnostics_changed {
        a.dialogs.refresh_about();
    }
    let connection = a.dialog_context.connection.borrow();
    let closed = connection.closed_sessions > a.closed_sessions;
    a.closed_sessions = connection.closed_sessions;
    let exit = if closed {
        a.dialog_context.preferences.get().game_exit
    } else {
        GameExit::KeepRunning
    };
    let action = a.launch.advance(&connection, Instant::now());
    let launch = action == crate::connection::LaunchAction::OpenSteam;
    let timeout = action == crate::connection::LaunchAction::TimedOut;
    let label = if a.launch.pending() {
        "Starting StarRupture…"
    } else {
        connection.label()
    };
    a.startup.update(window, &connection, a.dialog_context.preferences.get(), a.launch.pending());
    if a.tray_status != label {
        a.tray_status = label.into();
        let mut icon = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: 1,
            uFlags: NIF_TIP,
            ..Default::default()
        };
        let tip = wide(&format!("StarRupture Overlay\n{label}"));
        let count = tip.len().min(icon.szTip.len() - 1);
        icon.szTip[..count].copy_from_slice(&tip[..count]);
        // SAFETY: NOTIFYICONDATAW is initialized with its exact cbSize and bounded terminated
        // tooltip; its icon/window handles remain live for this synchronous shell call.
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &icon);
        }
    }
    // Release the connection borrow before opening windows or invoking the shell.
    drop(connection);
    if launch && let Err(error) = crate::desktop::launch_game(window) {
        // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread
        // access obeys app()'s exclusive-borrow contract and does not let the reference escape.
        if let Some(a) = unsafe { app(window) } {
            a.launch.failed();
        }
        show_error(window, &error.to_string());
    }
    if timeout {
        show_error(
            window,
            "StarRupture was not detected within two minutes. Check Steam, then use Start StarRupture to try again.",
        );
    }
    match exit {
        GameExit::KeepRunning => {}
        // SAFETY: Only scalar event data/IDs are queued to the retained UI HWND; no pointer to a
        // Rust stack value or borrow crosses the asynchronous message boundary.
        GameExit::Exit => unsafe {
            PostMessageW(window, WM_CLOSE, 0, 0);
        },
        // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread
        // access obeys app()'s exclusive-borrow contract and does not let the reference escape.
        GameExit::Ask => unsafe {
            if let Some(context) = app(window).map(|a| a.dialog_context.clone()) {
                open_dialog(window, dialogs::EXIT_PROMPT, context);
            }
        },
    }
}
fn show_error(window: HWND, message: &str) {
    // SAFETY: Title/message buffers are terminated UTF-16 and live for the modal call; the borrowed
    // owner HWND is valid and App/RefCell borrows have been released before message dispatch.
    unsafe {
        MessageBoxW(
            window,
            wide(message).as_ptr(),
            wide("StarRupture Overlay").as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}
/// # Safety
/// window must be a live overlay with valid boxed App state on its UI thread; callers must
/// release previous App borrows before opening the dialog.
unsafe fn open_dialog(window: HWND, kind: u16, context: dialogs::Context) {
    // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread access
    // obeys app()'s exclusive-borrow contract and does not let the reference escape.
    let result = if let Some(a) = unsafe { app(window) } {
        a.dialogs.open(kind, window, context)
    } else {
        return;
    };
    if let Err(error) = result {
        show_error(window, &error.to_string());
    }
}
/// # Safety
/// Call only for WM_PAINT on the live overlay HWND with exclusive App access and a retained
/// UI-thread renderer.
unsafe fn paint(window: HWND) {
    // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread access
    // obeys app()'s exclusive-borrow contract and does not let the reference escape.
    let Some(a) = (unsafe { app(window) }) else {
        return;
    };
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: This WM_PAINT handler owns the live window; PAINTSTRUCT is writable local storage and
    // BeginPaint/EndPaint are paired on the same UI thread.
    let dc = unsafe { BeginPaint(window, &mut ps) };
    // SAFETY: This WM_PAINT handler owns the live window; PAINTSTRUCT is writable local storage and
    // BeginPaint/EndPaint are paired on the same UI thread.
    unsafe {
        let wave = a.preview.is_some() || a.countdown_eligible;
        if (wave || a.raid.is_some())
            && !a.renderer.render(
                window,
                dc,
                wave.then_some(&a.frame),
                a.wave_height,
                a.raid.as_ref(),
            )
        {
            eprintln!("Overlay: layered frame update failed: {}", std::io::Error::last_os_error());
        }
        EndPaint(window, &ps)
    };
}
/// # Safety
/// window must retain its boxed App on the owning UI thread; callers must not retain App
/// borrows while the popup dispatches messages.
unsafe fn menu(window: HWND) {
    // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread access
    // obeys app()'s exclusive-borrow contract and does not let the reference escape.
    let Some(a) = (unsafe { app(window) }) else {
        return;
    };
    let (connection, diagnostics_ready) = {
        let reading = a.shared.lock().unwrap_or_else(|error| error.into_inner());
        (reading.connection.clone(), support::available(a, &reading))
    };
    let running = connection.running() || a.preview.is_some();
    let hidden = a.hidden;
    let launching = a.launch.pending();
    let context = a.dialog_context.clone();
    use crate::status::{MenuEntry, TrayMenu};
    let mut entries = Vec::new();
    let action = |id, label, divider_after| MenuEntry {
        id,
        label,
        disabled: false,
        divider_after,
    };
    if running {
        entries.push(action(
            1,
            if hidden {
                "Show overlay"
            } else {
                "Hide overlay"
            },
            true,
        ));
    } else if connection.can_launch() {
        entries.push(MenuEntry {
            id: 5,
            label: if launching {
                "Starting StarRupture…"
            } else {
                "Start StarRupture"
            },
            disabled: launching,
            divider_after: true,
        });
    }
    entries.extend([
        action(6, "Settings…", false),
        action(7, "About…", true),
        MenuEntry {
            id: 8,
            label: "Save diagnostics…",
            disabled: !diagnostics_ready,
            divider_after: true,
        },
        action(4, "Exit", false),
    ]);
    let Some(menu) = TrayMenu::new(window, &connection, launching, entries) else {
        return;
    };
    let mut cursor = POINT::default();
    // SAFETY: The UI thread uses owned overlay/menu HWNDs and borrowed comparison handles; native
    // position/style values are scalar, and referenced menu/state objects remain alive through
    // synchronous dispatch.
    unsafe {
        GetCursorPos(&mut cursor);
        SetForegroundWindow(window);
    }
    // SAFETY: The UI thread uses owned overlay/menu HWNDs and borrowed comparison handles; native
    // position/style values are scalar, and referenced menu/state objects remain alive through
    // synchronous dispatch.
    let choice = unsafe {
        TrackPopupMenu(
            menu.handle(),
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            cursor.x,
            cursor.y,
            0,
            window,
            std::ptr::null(),
        )
    };
    drop(menu);
    // SAFETY: The queued message contains no pointers or owned data.
    unsafe { PostMessageW(window, WM_NULL, 0, 0) };
    match choice {
        1 => {
            // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread
            // access obeys app()'s exclusive-borrow contract and does not let the reference escape.
            if let Some(a) = unsafe { app(window) } {
                a.hidden = !a.hidden;
                a.sync_layout_shortcut(window);
            }
        }
        // SAFETY: Only this UI/fixture owner destroys its HWND; boxed callback state remains alive
        // until DestroyWindow completes, and stale handles are validated by Win32.
        4 => unsafe {
            DestroyWindow(window);
        },
        // SAFETY: Only scalar event data/IDs are queued to the retained UI HWND; no pointer to a
        // Rust stack value or borrow crosses the asynchronous message boundary.
        5 => unsafe {
            PostMessageW(window, LAUNCH_GAME, 0, 0);
        },
        // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread
        // access obeys app()'s exclusive-borrow contract and does not let the reference escape.
        6 => unsafe {
            open_dialog(window, dialogs::SETTINGS, context);
        },
        // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread
        // access obeys app()'s exclusive-borrow contract and does not let the reference escape.
        7 => unsafe {
            open_dialog(window, dialogs::ABOUT, context);
        },
        // SAFETY: The request queues only a command to the retained, UI-owned HWND.
        8 => unsafe {
            PostMessageW(window, dialogs::SAVE_DIAGNOSTICS, 0, 0);
        },
        _ => {}
    }
}
/// # Safety
/// Call on the owner window's UI thread with no live App borrow.
unsafe fn open_panel_layout(window: HWND) {
    // SAFETY: The caller owns the App window and no other App borrow is live. The editor has
    // independent callback state. End this borrow before showing any error dialog.
    let result = unsafe { app(window) }.and_then(|a| {
        if !a.panel_layout.owns_shortcut() || !a.layout_shortcut_allowed() {
            return None;
        }
        let preferences = a.dialog_context.preferences.get();
        Some(a.panel_layout.open(window, a.game, preferences, &a.recipe).map(|()| {
            a.codex.close();
            a.sync_layout_shortcut(window);
        }))
    });
    match result {
        Some(Ok(())) => {
            // SAFETY: Request normal visibility processing after editing takes focus.
            unsafe { PostMessageW(window, READING_READY, 0, 0) };
        }
        Some(Err(error)) => show_error(window, &error.to_string()),
        None => {}
    }
}

/// # Safety
/// Windows must supply message-specific valid parameters for this registered class;
/// WM_NCCREATE must receive the App box retained through the message loop.
unsafe extern "system" fn procedure(window: HWND, message: u32, w: usize, l: isize) -> isize {
    // SAFETY: The message uses a live native menu structure and item data backed by the retained
    // menu rows; the synchronous handler does not retain either pointer.
    if let Some(result) = unsafe { crate::status::menu_message(message, l) } {
        return result;
    }
    match message {
        panel_layout::FINISHED => {
            // SAFETY: Posted editor messages are handled only on the owning UI thread.
            let result = unsafe { app(window) }.map(|a| a.panel_layout.finish(w as HWND, a.game));
            if let Some(Err(error)) = result {
                show_error(window, &format!("Could not save panel positions: {error:#}"));
            }
            // SAFETY: Queue the normal geometry and visibility update for our main window.
            unsafe { PostMessageW(window, READING_READY, 0, 0) };
            0
        }
        LAUNCH_GAME => {
            // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread
            // access obeys app()'s exclusive-borrow contract and does not let the reference escape.
            if let Some(a) = unsafe { app(window) } {
                a.launch.request();
            }
            // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread
            // access obeys app()'s exclusive-borrow contract and does not let the reference escape.
            unsafe {
                update_connection(window);
            }
            0
        }
        dialogs::SAVE_DIAGNOSTICS => {
            // SAFETY: The report copies only owned scalar and static metadata. The App borrow
            // ends before the file dialog enters its own message loop.
            if let Some(report) = (unsafe { app(window) }).and_then(|app| support::report(app)) {
                let requested = w as HWND;
                // SAFETY: IsWindow validates the supplied dialog handle before it is used.
                let owner = if !requested.is_null() && unsafe { IsWindow(requested) } != 0 {
                    requested
                } else {
                    window
                };
                support::save(owner, &report);
            }
            0
        }
        dialogs::OPEN_SETTINGS_ERROR => {
            let owner = w as HWND;
            // SAFETY: The queued Settings handle is validated against the live dialog list.
            let result = unsafe { app(window) }.map(|a| a.dialogs.open_save_error(owner));
            if let Some(Err(error)) = result {
                show_error(window, &error.to_string());
            }
            0
        }
        dialogs::OPEN_NOTICES => {
            let owner = w as HWND;
            // SAFETY: The queued About handle is validated against the live dialog list.
            let result = unsafe { app(window) }.map(|a| a.dialogs.open_notices(owner));
            if let Some(Err(error)) = result {
                show_error(window, &error.to_string());
            }
            0
        }
        WM_NCCREATE => {
            // SAFETY: WM_NCCREATE supplies a valid CREATESTRUCTW for this callback; lpCreateParams
            // points to the App box retained through the message loop.
            let create = unsafe { &*(l as *const CREATESTRUCTW) };
            // SAFETY: This is an owned window on its UI thread; a stored creation-state pointer
            // remains boxed through HWND teardown, and changing native style bits does not transfer
            // Rust ownership.
            unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize) };
            1
        }
        COMPASS_READY => {
            // SAFETY: Message dispatch owns exclusive UI-thread access to the retained App.
            unsafe { compass_tick(window) };
            0
        }
        WM_TIMER if w == COMPASS_TIMER => {
            // SAFETY: This timer is scoped to the owned overlay and retained App.
            unsafe { compass_tick(window) };
            0
        }
        WM_TIMER if w == FOCUS_RESTORE_TIMER => {
            // SAFETY: This is the owned HUD HWND. The temporary timer and App are UI-thread owned.
            if let Some(a) = unsafe { app(window) }
                && a.focus_restore_until.is_some_and(|until| Instant::now() < until)
                && !a.hidden
                && a.codex.backdrop().is_null()
                && crate::compass::focused(a.game)
            {
                crate::stacking::restore_visible_hud(window, a.game);
            } else {
                // SAFETY: Stops the short-lived timer on the owned HUD window.
                unsafe { KillTimer(window, FOCUS_RESTORE_TIMER) };
            }
            0
        }
        crate::window_events::CHANGED => {
            let foreground_changed = crate::window_events::acknowledge();
            // SAFETY: Refresh the foreground-scoped key on this owned UI thread.
            if foreground_changed && let Some(a) = unsafe { app(window) } {
                a.sync_layout_shortcut(window);
            }
            // Focus recovery must not wait for the reader mutex, timing/geometry
            // work, or the next low-priority WM_TIMER. Reuse the checked game HWND.
            // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread
            // access obeys app()'s exclusive-borrow contract and does not let the reference escape.
            if let Some(a) = unsafe { app(window) }
                && !a.hidden
                && !a.panel_layout.editing()
                && a.preview.is_none()
            {
                if foreground_changed
                    && a.codex.backdrop().is_null()
                    && crate::compass::focused(a.game)
                {
                    // Windows can raise portions of the game window more than once while
                    // activating it. Check the HUD again during that bounded transition.
                    a.focus_restore_until = Some(Instant::now() + FOCUS_RESTORE_DURATION);
                    // SAFETY: Registers a timer with a scalar ID on this owned HWND.
                    unsafe {
                        SetTimer(window, FOCUS_RESTORE_TIMER, FOCUS_RESTORE_INTERVAL_MS, None)
                    };
                }
                if a.focus_restore_until.is_some_and(|until| Instant::now() < until)
                    && a.codex.backdrop().is_null()
                {
                    crate::stacking::restore_visible_hud(window, a.game);
                }
                if a.countdown_eligible || a.raid.is_some() {
                    crate::stacking::follow_hud(window, a.game, a.codex.backdrop());
                }
                a.recipe.shortcut(
                    window,
                    a.game,
                    a.dialog_context.preferences.get().recipe_tracker,
                );
                a.recipe.follow(a.game, a.codex.backdrop(), a.codex.window_handle());
                a.compass.set_minimap_backdrop(a.game, a.codex.backdrop());
                a.compass.follow(a.game);
                a.codex.follow_rail(a.game);
            }
            0
        }
        WM_TIMER | READING_READY => {
            // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread
            // access obeys app()'s exclusive-borrow contract and does not let the reference escape.
            unsafe { tick(window) };
            0
        }
        crate::recipe_tracker::ITEM_CLICK => {
            // SAFETY: This message belongs to the live overlay and is dispatched on its UI thread.
            if let Some(a) = unsafe { app(window) }
                && !a.hidden
                && a.dialog_context.preferences.get().codex_enabled
                && let Some(item) = a.recipe.take_clicked_item()
            {
                a.codex.request_item(item);
            }
            0
        }
        crate::recipe_tracker::MOUSE_CLICK => {
            // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread
            // access obeys app()'s exclusive-borrow contract and does not let the reference escape.
            if let Some(a) = unsafe { app(window) } {
                a.recipe.mouse_pressed(
                    a.game,
                    w as u32,
                    [l as u32 as i32, ((l as u64) >> 32) as u32 as i32],
                );
            }
            0
        }
        WM_HOTKEY if w == panel_layout::HOTKEY => {
            // SAFETY: This command is dispatched on the owner window's UI thread.
            unsafe { open_panel_layout(window) };
            0
        }
        WM_HOTKEY => {
            // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread
            // access obeys app()'s exclusive-borrow contract and does not let the reference escape.
            if let Some(a) = unsafe { app(window) } {
                if w == crate::codex::HOTKEY {
                    a.codex.pressed(a.game, l);
                } else {
                    a.recipe.pressed(w, a.game);
                }
            }
            0
        }
        WM_PAINT => {
            // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread
            // access obeys app()'s exclusive-borrow contract and does not let the reference escape.
            unsafe { paint(window) };
            0
        }
        WM_SIZE => {
            let width = (l as u32 & 0xffff) as i32;
            let height = ((l as u32 >> 16) & 0xffff) as i32;
            let points = panel_points(width, height, 0);
            // SAFETY: The point array and dimensions are local bounded geometry; a created region
            // is deleted on failure or transferred to Windows only after SetWindowRgn succeeds.
            let region = unsafe { CreatePolygonRgn(points.as_ptr(), points.len() as i32, WINDING) };
            // SAFETY: The point array and dimensions are local bounded geometry; a created region
            // is deleted on failure or transferred to Windows only after SetWindowRgn succeeds.
            if !region.is_null() && unsafe { SetWindowRgn(window, region, 1) } == 0 {
                // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers
                // match their lengths. Owned GDI objects are restored/deselected before deletion;
                // stock/system objects remain borrowed.
                unsafe { DeleteObject(region) };
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
        WM_NCHITTEST => HTTRANSPARENT as isize,
        TRAY => {
            if l as u32 == WM_RBUTTONUP {
                // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-
                // thread access obeys app()'s exclusive-borrow contract and does not let the
                // reference escape.
                unsafe { menu(window) }
            } else if matches!(l as u32, WM_LBUTTONDBLCLK | NIN_BALLOONUSERCLICK)
                // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-
                // thread access obeys app()'s exclusive-borrow contract and does not let the
                // reference escape.
                && let Some(a) = unsafe { app(window) }
            {
                let notification_clicked = l as u32 == NIN_BALLOONUSERCLICK;
                let action = if notification_clicked {
                    a.startup.take_notification_action()
                } else {
                    None
                };
                match action {
                    Some(startup::NotificationAction::LaunchGame) => {
                        // SAFETY: The window is live and the queued message carries only scalar IDs.
                        unsafe { PostMessageW(window, LAUNCH_GAME, 0, 0) };
                    }
                    Some(startup::NotificationAction::ViewUpdate(update)) => {
                        if let Err(error) = update.open(window) {
                            eprintln!("Could not open update details: {error}");
                        }
                    }
                    None => {
                        let kind = if notification_clicked {
                            dialogs::ABOUT
                        } else {
                            dialogs::SETTINGS
                        };
                        let context = a.dialog_context.clone();
                        // SAFETY: The App borrow has ended before the dialog accesses it.
                        unsafe { open_dialog(window, kind, context) };
                    }
                }
            };
            0
        }
        WM_DESTROY => {
            // SAFETY: The window stores the live boxed App installed at WM_NCCREATE; this UI-thread
            // access obeys app()'s exclusive-borrow contract and does not let the reference escape.
            if let Some(a) = unsafe { app(window) } {
                a.panel_layout.sync_shortcut(window, false);
                a.stop.request()
            };
            let icon = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: window,
                uID: 1,
                ..Default::default()
            };
            // SAFETY: NOTIFYICONDATAW is initialized with its exact cbSize and bounded terminated
            // tooltip; its icon/window handles remain live for this synchronous shell call.
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &icon);
                KillTimer(window, 1);
                KillTimer(window, FOCUS_RESTORE_TIMER);
                PostQuitMessage(0)
            };
            0
        }
        // SAFETY: This callback forwards the original Win32 message parameters unchanged; message-
        // owned pointers remain valid for the synchronous default handling.
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}
// One normal HUD instance per interactive Windows session; tests bypass this.
struct Instance(HANDLE);
impl Instance {
    fn acquire() -> Result<Self> {
        // SAFETY: The terminated instance name stays live through creation, optional security
        // fields are null, and the returned mutex handle is retained by Instance.
        let handle = unsafe {
            CreateMutexW(std::ptr::null(), 0, wide("Local\\StarRuptureWaveOverlay").as_ptr())
        };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
        // identity themselves, and neither dereference Rust memory nor transfer ownership.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // SAFETY: This guard owns the non-shared Win32 handle returned by its creation/open API
            // and closes it once without transferring Rust memory.
            unsafe { CloseHandle(handle) };
            return Ok(Self(std::ptr::null_mut()));
        }
        Ok(Self(handle))
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: This guard owns the non-shared Win32 handle returned by its creation/open API
            // and closes it once without transferring Rust memory.
            unsafe { CloseHandle(self.0) };
        }
    }
}
fn enable_per_monitor_dpi() {
    // SAFETY: Call before creating UI HWNDs. This documented pseudo-handle transfers no ownership.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

pub fn run() -> Result<()> {
    let _fonts = crate::fonts::Fonts::load()?;
    let mut args = std::env::args().skip(1);
    let mut path: Option<PathBuf> = None;
    let mut preview_phase = None;
    let mut launch_game = false;
    let mut minimap = false;
    let mut windows_startup = false;
    if let Some(first) = args.next() {
        if first == "--prepare-recipe-assets"
            || first == "--prepare-codex-assets"
            || first == "--self-test-asset-wait"
            || first == "--self-test-asset-wait-child"
        {
            let path = args.next().ok_or("Missing asset operation path")?;
            if args.next().is_some() {
                return Err("Unexpected asset operation argument".into());
            }
            if first == "--prepare-codex-assets" {
                return Ok(starrupture_assets::codex::run(std::path::Path::new(&path))?);
            }
            if first == "--prepare-recipe-assets" {
                return Ok(starrupture_assets::run(std::path::Path::new(&path))?);
            }
            return Ok(crate::recipe_tracker::asset_wait_fixture(
                std::path::Path::new(&path),
                first == "--self-test-asset-wait-child",
            )?);
        }
        if first == "--self-test-codex" || first == "--self-test-codex-live" {
            let dir = args.next().ok_or("Missing catalogue diagnostic directory")?;
            if args.next().is_some() {
                return Err("Unexpected catalogue argument".into());
            }
            return Ok(crate::codex::self_test(
                std::path::Path::new(&dir),
                first == "--self-test-codex-live",
            )?);
        }
        if first == "--self-test-asset-disabled" {
            let dir = args.next().ok_or("Missing disabled asset setup directory")?;
            return Ok(crate::recipe_tracker::self_test_asset_disabled(std::path::Path::new(
                &dir,
            ))?);
        }
        if first == "--self-test-wave-layout" {
            let dir = args.next().ok_or("Missing wave diagnostic directory")?;
            return Ok(starrupture_overlay_reader::self_test_wave_layout(std::path::Path::new(
                &dir,
            ))?);
        }
        if first == "--self-test-asset-cancel" {
            let dir = args.next().ok_or("Missing asset cancellation directory")?;
            return Ok(crate::recipe_tracker::self_test_asset_cancel(std::path::Path::new(&dir))?);
        }
        if first == "--self-test-asset-setup" {
            let dir = args.next().ok_or("Missing asset setup directory")?;
            return Ok(crate::recipe_tracker::self_test_asset_setup(std::path::Path::new(&dir))?);
        }
        if first == "--self-test-recipes" {
            let dir = args.next().ok_or("Missing recipe render directory")?;
            return Ok(crate::recipe_tracker::self_test(std::path::Path::new(&dir))?);
        }
        if first == "--self-test-recipe-reader" {
            let dir = args.next().ok_or("Missing recipe reader directory")?;
            let recipe = args.next();
            if args.next().is_some() {
                return Err("Unexpected recipe reader argument".into());
            }
            return Ok(starrupture_overlay_reader::recipe::self_test_recipe(
                std::path::Path::new(&dir),
                &crate::recipe_tracker::diagnostic_catalogue()?,
                recipe.as_deref().unwrap_or("/Game/Chimera/Crafting/CR_Biofilament"),
            )?);
        }
        if first == "--self-test-recipe-warmup" {
            let dir = args.next().ok_or("Missing recipe warmup directory")?;
            return Ok(starrupture_overlay_reader::recipe::self_test_warmup(
                std::path::Path::new(&dir),
                &crate::recipe_tracker::diagnostic_catalogue()?,
            )?);
        }
        #[cfg(debug_assertions)]
        if first == "--self-test-recipe-probe" {
            let dir = args.next().ok_or("Missing recipe diagnostic directory")?;
            return Ok(starrupture_overlay_reader::recipe::probe(std::path::Path::new(&dir))?);
        }
        if first == "--self-test-updates" {
            if args.next().is_some() {
                return Err("Unexpected update test argument".into());
            }
            println!("Latest stable version: {}", crate::dialogs::latest_stable()?);
            return Ok(());
        }
        if first == "--self-test-dialogs" {
            enable_per_monitor_dpi();
            let directory = args.next().ok_or("Missing dialog test directory")?;
            let paks = args.next().map(PathBuf::from);
            if args.next().is_some() {
                return Err("Unexpected dialog test argument".into());
            }
            let directory = std::path::Path::new(&directory);
            crate::dialogs::self_test(directory, paks.as_deref())?;
            return startup::capture(directory);
        }
        if first == "--self-test-recipe-identity" {
            let directory =
                PathBuf::from(args.next().ok_or("Identity diagnostic directory required")?);
            if args.next().is_some() {
                return Err("Unexpected identity diagnostic argument".into());
            }
            return Ok(starrupture_overlay_reader::recipe_pins::self_test(&directory)?);
        }
        if first == "--self-test-feature-workers" {
            let directory =
                PathBuf::from(args.next().ok_or("Worker diagnostic directory required")?);
            if args.next().is_some() {
                return Err("Unexpected worker diagnostic argument".into());
            }
            return Ok(starrupture_overlay_reader::overlay_stream::self_test_workers(
                &directory,
                &crate::recipe_tracker::diagnostic_catalogue()?,
            )?);
        }
        if first == "--self-test-minimap-assets" {
            let game = PathBuf::from(args.next().ok_or("Installed Paks directory required")?);
            let directory =
                PathBuf::from(args.next().ok_or("Private diagnostics directory required")?);
            if args.next().is_some() || !directory.is_absolute() {
                return Err("Invalid minimap diagnostic directory".into());
            }
            return Ok(starrupture_assets::minimap::self_test(&game, &directory)?);
        }
        if first == "--self-test-compass-warmup" {
            let directory = PathBuf::from(args.next().ok_or("Compass warmup directory required")?);
            if args.next().is_some() {
                return Err("Unexpected compass warmup argument".into());
            }
            return Ok(starrupture_overlay_reader::compass::self_test_warmup(&directory)?);
        }
        if first == "--self-test-compass-reader" {
            let directory =
                PathBuf::from(args.next().ok_or("Compass diagnostic directory required")?);
            if args.next().is_some() {
                return Err("Unexpected compass diagnostic argument".into());
            }
            return Ok(starrupture_overlay_reader::compass::self_test(&directory)?);
        }
        if first == "--self-test-compass" {
            let directory = PathBuf::from(args.next().ok_or("Compass render directory required")?);
            if args.next().is_some() {
                return Err("Unexpected compass render argument".into());
            }
            return crate::compass::self_test(&directory);
        }
        if first == "--self-test-icons" {
            if args.next().is_some() {
                return Err("Unexpected icon-test argument".into());
            }
            return Ok(crate::icons::self_test()?);
        }
        if first == "--self-test-idle-presence" {
            println!(
                "{:?}",
                starrupture_overlay_reader::overlay_stream::presence_without_features()
            );
            return Ok(());
        }
        if first == "--self-test-window-events" {
            if args.next().is_some() {
                return Err("Unexpected event-test argument".into());
            }
            return window_events_self_test();
        }
        if first == "--self-test-stacking" {
            if args.next().is_some() {
                return Err("Unexpected stacking test argument".into());
            }
            return crate::stacking::self_test();
        }
        if first == "--self-test-reader" {
            let dir = args.next().ok_or("Missing reader test directory")?;
            if args.next().is_some() {
                return Err("Unexpected reader test argument".into());
            }
            return crate::stream_client::self_test(std::path::Path::new(&dir));
        }
        if first == "--self-test-window" {
            if args.next().is_some() {
                return Err("Unexpected window self-test argument".into());
            }
            return window_self_test();
        }
        if first == "--self-test-dir" {
            let dir = args.next().ok_or("Missing self-test directory")?;
            if args.next().is_some() {
                return Err("Unexpected self-test argument".into());
            }
            return self_test(std::path::Path::new(&dir));
        }
        args = std::env::args().skip(1);
    }
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--launch-game" => launch_game = true,
            "--minimap" => minimap = true,
            crate::desktop::WINDOWS_STARTUP_ARG => windows_startup = true,
            "--config" => path = Some(args.next().ok_or("Missing configuration path")?.into()),
            "--preview-stage" => preview_phase = Some(args.next().ok_or("Missing preview phase")?),
            _ => return Err("Usage: starrupture-overlay [--config FILE] [--launch-game] [--minimap] [--windows-startup] [--preview-stage waiting|PreWave|Moving|FadeoutEarly|FadeoutCooling|Fadeout|Growback|unavailable]".into()),
        }
    }
    if let Some(phase) = &preview_phase
        && ![
            "waiting",
            "PreWave",
            "Moving",
            "FadeoutEarly",
            "FadeoutCooling",
            "Fadeout",
            "Growback",
            "unavailable",
        ]
        .contains(&phase.as_str())
    {
        return Err("Unknown preview stage".into());
    }
    if launch_game && preview_phase.is_some() {
        return Err("Game launch cannot be combined with a preview".into());
    }
    let path = path.map(std::path::absolute).transpose()?;
    let mut config = Config::load(path.as_deref())?;
    if preview_phase.is_none() && !config.live_enabled {
        return Err("Live reading is disabled by the supplied configuration".into());
    }
    if config.cache_directory.is_none() {
        let local = std::env::var_os("LOCALAPPDATA")
            .ok_or("Local application-data directory unavailable")?;
        config.cache_directory =
            Some(PathBuf::from(local).join("StarRuptureWaveOverlay").join("cache"));
    }
    let _instance = Instance::acquire()?;
    if _instance.0.is_null() {
        if launch_game {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                let existing =
                    // SAFETY: The message buffers/class strings are initialized and live for these
                    // UI-thread calls; callback-owned data remains retained until synchronous
                    // dispatch finishes.
                    unsafe { FindWindowW(wide("StarRuptureWaveTimer").as_ptr(), std::ptr::null()) };
                if !existing.is_null() {
                    // SAFETY: Only scalar event data/IDs are queued to the retained UI HWND; no
                    // pointer to a Rust stack value or borrow crosses the asynchronous message
                    // boundary.
                    if unsafe { PostMessageW(existing, LAUNCH_GAME, 0, 0) } == 0 {
                        return Err(std::io::Error::last_os_error().into());
                    }
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(
                        "The existing overlay is still starting. Try the shortcut again.".into()
                    );
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        return Ok(());
    }

    enable_per_monitor_dpi();
    let preferences_path = preferences::directory()?.join("preferences.json");
    let preferences_diagnostics = Rc::new(preferences::Diagnostics::default());
    let mut preferences_warning = None;
    let mut preferences = match preferences::load(&preferences_path) {
        Ok(value) => value,
        Err(error) => {
            let failure = preferences::Failure::from_error(&error);
            preferences_diagnostics.load.set(Some(failure));
            preferences_warning = Some(failure.detail(&error));
            Preferences::default()
        }
    };
    preferences.minimap.enabled |= minimap;
    let panel_layout =
        panel_layout::Layout::load(preferences_path.with_file_name("panel-layout.json"));
    let recipe = crate::recipe_tracker::Panel::new();
    let layout_summary = panel_layout.summary(preferences, &recipe);
    let layout_store = panel_layout.store();
    let dialog_context = dialogs::Context {
        preferences: Rc::new(Cell::new(preferences)),
        connection: Rc::new(RefCell::new(Connection::default())),
        preferences_path,
        preferences_diagnostics,
        config: path,
        diagnostic: false,
        diagnostics_ready: Rc::new(Cell::new(false)),
        minimap_status: Rc::new(RefCell::new(String::new())),
        recipe_status: Rc::new(RefCell::new(String::new())),
        layout_summary: Rc::new(Cell::new(layout_summary)),
        layout_store,
    };

    if let Some(detail) = preferences_warning
        && let Err(error) = dialogs::show_preferences_warning(dialog_context.clone(), &detail)
    {
        eprintln!("{error}");
        show_error(
            std::ptr::null_mut(),
            &format!("Preferences unavailable: {detail}. The overlay will use default settings."),
        );
    }

    let stop = Arc::new(StopSignal::default());
    let shared = Arc::new(Mutex::new(Reading {
        compass: None,
        minimap_sample: None,
        minimap_session: 0,
        raid_reading: None,
        raid: None,
        navigation: Arc::new(Default::default()),
        no_world: false,
        gameplay_ready: false,
        value: None,
        menu: None,
        process: 0,
        connection: Connection::default(),
    }));
    let class = wide("StarRuptureWaveTimer");
    // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
    // identity themselves, and neither dereference Rust memory nor transfer ownership.
    let module = unsafe { GetModuleHandleW(std::ptr::null()) };
    let app_icons = crate::icons::Icons::load()?;
    let wc = WNDCLASSW {
        hIcon: app_icons.large,
        lpfnWndProc: Some(procedure),
        hInstance: module,
        lpszClassName: class.as_ptr(),
        // SAFETY: The module/resource identifiers or terminated path are valid for the synchronous
        // lookup; shared image handles are borrowed, while explicitly extracted copies retain their
        // documented owners.
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        ..Default::default()
    };
    // SAFETY: The class structure is initialized, its terminated name is live during registration,
    // and the callback has the Win32 ABI and remains in this module.
    if unsafe { RegisterClassW(&wc) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let mut app = Box::new(App {
        runtime: None,
        panel_layout,
        panel_status: None,
        compass: crate::compass::Panel::default(),
        raid: None,
        wave_height: None,
        focus_restore_until: None,
        codex: crate::codex::Panel::with_cache(config.cache_directory.clone()),
        recipe,
        dialogs: Dialogs::default(),
        dialog_context,
        closed_sessions: 0,
        launch: {
            let mut launch = crate::connection::Launch::default();
            if launch_game {
                launch.request();
            }
            launch
        },
        tray_status: String::new(),
        startup: startup::Startup::default(),
        shared,
        stop: stop.clone(),
        frame: preview("unavailable"),
        presenter: HudPresenter::default(),
        renderer: LayerRenderer::default(),
        preview: preview_phase,
        hidden: false,
        countdown_eligible: false,
        pause_position: false,
        game: std::ptr::null_mut(),
    });
    // SAFETY: The registered callback has the Win32 ABI, class/title strings remain live during
    // creation, and any creation-state box stays at a stable address until after the new HWND is
    // destroyed.
    let window = unsafe {
        CreateWindowExW(
            crate::stacking::EXTENDED_STYLE,
            class.as_ptr(),
            wide("StarRupture Overlay").as_ptr(),
            WS_POPUP,
            100,
            100,
            220,
            80 + STAGE_TOP_PADDING,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            module,
            (&mut *app as *mut App).cast::<c_void>(),
        )
    };
    if window.is_null() {
        stop.request();
        return Err(std::io::Error::last_os_error().into());
    }
    app_icons.set_window(window);
    let mut icon = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: TRAY,
        hIcon: app_icons.small,
        ..Default::default()
    };
    let tip = wide("StarRupture Overlay — right-click for controls");
    icon.szTip[..tip.len()].copy_from_slice(&tip);
    // SAFETY: NOTIFYICONDATAW is initialized with its exact cbSize and bounded terminated tooltip;
    // its icon/window handles remain live for this synchronous shell call.
    if unsafe { Shell_NotifyIconW(NIM_ADD, &icon) } == 0 {
        // SAFETY: Only this UI/fixture owner destroys its HWND; boxed callback state remains alive
        // until DestroyWindow completes, and stale handles are validated by Win32.
        unsafe { DestroyWindow(window) };
        return Err("Could not create overlay exit/control tray icon".into());
    }
    let window_events = if app.preview.is_none() {
        match crate::window_events::WindowEvents::install(window) {
            Ok(events) => {
                eprintln!("OS window notifications active (out of context, no injection).");
                Some(events)
            }
            Err(error) => {
                eprintln!("Window notifications unavailable; UI timer fallback: {error}");
                None
            }
        }
    } else {
        None
    };
    if app.preview.is_none() {
        if !minimap {
            crate::desktop::refresh_launch_targets();
        }
        app.startup.start(
            window,
            !windows_startup,
            app.dialog_context.preferences.get().check_updates_on_startup,
            app.dialog_context.preferences_path.with_file_name("last-automatic-update-check"),
        );
        app.runtime = Some(runtime::Runtime::new(config));
    }
    // SAFETY: These UI-thread APIs use scalar IDs or documented Win32 pseudo-handles;
    // callback/state ownership is retained separately and no Rust pointer is transferred.
    unsafe {
        SetTimer(window, 1, 100, None);
        SetTimer(window, COMPASS_TIMER, 33, None);
        tick(window)
    };
    eprintln!(
        "StarRupture Overlay running (PID{}); right-click its tray icon to hide, move or exit. Preview values are illustrative.",
        // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
        // identity themselves, and neither dereference Rust memory nor transfer ownership.
        unsafe { GetCurrentProcessId() }
    );
    let mut message = MSG::default();
    loop {
        // SAFETY: The message buffers/class strings are initialized and live for these UI-thread
        // calls; callback-owned data remains retained until synchronous dispatch finishes.
        let state = unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) };
        if state <= 0 {
            break;
        }
        app.dialogs.prune();
        if app.codex.translate(&message) || app.dialogs.translate(&message) {
            continue;
        }
        // SAFETY: The message buffers/class strings are initialized and live for these UI-thread
        // calls; callback-owned data remains retained until synchronous dispatch finishes.
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message)
        };
    }
    drop(app.runtime.take());
    drop(app.dialogs);
    drop(window_events);
    stop.request();

    Ok(())
}

/// # Safety
/// The HWND must retain its boxed App on this UI thread with exclusive access.
unsafe fn compass_tick(window: HWND) {
    // SAFETY: The dispatcher retains the App through HWND teardown and owns this UI thread.
    let Some(a) = (unsafe { app(window) }) else {
        return;
    };
    let settings = a.dialog_context.preferences.get();
    if let Ok(state) = a.shared.try_lock() {
        let pid = if (settings.codex_enabled || settings.rail_tooltip.enabled)
            && a.preview.is_none()
            && state.gameplay_ready
            && state.connection.connected
            && !state.no_world
        {
            state.process
        } else {
            0
        };
        drop(state);
        let shortcut = (settings.codex_enabled && !settings.codex_shortcut_conflicts())
            .then_some(settings.codex_shortcut);
        let previous_backdrop = a.codex.backdrop();
        a.codex.tick(
            window,
            (a.game, pid),
            shortcut,
            crate::codex::Visibility {
                visible: pid != 0 && !a.hidden,
                paused: a.pause_position,
                codex_enabled: settings.codex_enabled,
            },
            (a.recipe.tracker(), a.recipe.game_cursor()),
            settings.rail_tooltip,
        );
        let backdrop = a.codex.backdrop();
        if previous_backdrop != backdrop {
            if a.countdown_eligible || a.raid.is_some() {
                crate::stacking::follow_hud(window, a.game, backdrop);
            }
            a.recipe.follow(a.game, backdrop, a.codex.window_handle());
        }
    }
    a.compass.set_minimap_backdrop(a.game, a.codex.backdrop());
    let configured = (settings.compass_enabled || settings.minimap.enabled)
        && !a.hidden
        && !a.panel_layout.editing()
        && a.preview.is_none();
    let Ok(r) = a.shared.try_lock() else {
        return;
    };
    let ready = r.gameplay_ready && r.connection.connected && !r.no_world;
    let paused = a.pause_position || r.menu.is_some_and(|(menu, _)| menu);
    a.compass.minimap_menu(
        a.game,
        (configured && ready && settings.minimap.enabled).then_some(r.minimap_session),
        paused,
        settings.minimap,
        settings.recipe_tracker,
        a.panel_layout.placement(panel_layout::Panel::Minimap),
    );
    let allowed = configured && r.gameplay_ready && !paused;
    let focused = crate::compass::focused(a.game);
    let enabled = allowed && focused && crate::compass::gameplay_cursor();
    let minimap_enabled = allowed && focused && settings.minimap.enabled;
    r.navigation.configure(configured);
    r.navigation.set_minimap(settings.minimap.enabled);
    r.navigation.set_underground_caves(settings.minimap.underground_caves);
    r.navigation.set_fog_of_war(settings.minimap.enabled && !settings.minimap.hide_fog_of_war);
    r.navigation.set(enabled || minimap_enabled);
    let now = now_ms().max(0) as u64;
    let recovering = a.compass.recovering_focus(
        a.game,
        allowed && r.connection.connected && !r.no_world,
        focused,
        now,
    );
    let fresh = (enabled || minimap_enabled)
        && r.compass.as_ref().is_some_and(|sample| {
            sample.valid(now)
                && !sample.menu_open
                && (!settings.minimap.enabled
                    || sample.map_unlocked != Some(true)
                    || (sample.map_position.is_some()
                        && sample.map_heading.is_some()
                        && sample.terrain_layer.is_some()
                        && (settings.minimap.hide_fog_of_war || sample.fog.is_some())))
        });
    if recovering && !fresh {
        drop(r);
        a.compass.follow(a.game);
        return;
    }
    if allowed && !focused {
        let retain = !r.no_world && r.connection.connected;
        drop(r);
        if retain {
            a.compass.follow(a.game);
        } else {
            a.compass.hide();
        }
        return;
    }
    let sample = if !r.no_world {
        r.compass.clone()
    } else {
        None
    };
    let minimap_sample = if r.no_world {
        None
    } else {
        r.minimap_sample.clone().or_else(|| sample.clone().filter(|s| !s.menu_open))
    };
    let executable =
        (minimap_enabled && r.connection.connected).then(|| PathBuf::from(r.connection.location()));
    let navigation = r.navigation.clone();
    drop(r);
    a.compass.configure(a.dialog_context.preferences.get().compass);
    if let Err(e) = a.compass.update(a.game, sample, enabled && settings.compass_enabled) {
        a.compass.hide_compass();
        eprintln!("Compass rendering unavailable: {e}");
    }
    let minimap_status = a.compass.update_minimap(
        a.game,
        minimap_sample,
        executable.as_deref(),
        settings.minimap,
        settings.recipe_tracker,
        &navigation,
    );
    if a.dialog_context.minimap_status.borrow().as_str() != minimap_status {
        *a.dialog_context.minimap_status.borrow_mut() = minimap_status.into();
        a.dialogs.minimap_status_changed();
    }
}
fn minimap_sample_after_read(
    prior: Option<starrupture_observation_model::compass::Sample>,
    reading: Option<&starrupture_observation_model::compass::Sample>,
) -> Option<starrupture_observation_model::compass::Sample> {
    match reading {
        Some(sample) if sample.menu_open || sample.map_unlocked == Some(false) => None,
        Some(sample)
            if sample.map_position.is_some()
                && sample.terrain_layer.is_some()
                && sample.map_unlocked == Some(true) =>
        {
            Some(sample.clone())
        }
        // Rendering still enforces the original 250 ms freshness limit on the stored sample.
        _ => prior,
    }
}

fn reader(
    config: Config,
    shared: Arc<Mutex<Reading>>,
    stop: Arc<StopSignal>,
    window: usize,
    tracker: Option<starrupture_overlay_reader::recipe::Tracker>,
    features: runtime::Mask,
    setup: Option<Box<dyn starrupture_overlay_reader::recipe::AssetSetup>>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        use crate::stream_client::Update;
        let navigation = shared.lock().unwrap_or_else(|e| e.into_inner()).navigation.clone();
        let publish = |event: Update| {
            let compass_only = matches!(event, Update::Compass(_));
            let mut r = shared.lock().unwrap_or_else(|e| e.into_inner());
            match event {
                Update::Compass(value) => {
                    if r.gameplay_ready {
                        r.minimap_sample =
                            minimap_sample_after_read(r.minimap_sample.take(), value.as_ref());
                        r.compass = value;
                    }
                }
                Update::Status(status) => r.connection.update(status),
                Update::Reset(pid) => {
                    r.minimap_session = r.minimap_session.wrapping_add(1);
                    r.no_world = false;
                    r.connection.ready(pid);
                    r.process = pid;
                    r.menu = None;
                    r.value = None;
                    r.compass = None;
                    r.minimap_sample = None;
                    r.raid = None;
                    r.raid_reading = None;
                    r.gameplay_ready = false;
                }
                Update::Menu(menu, at, ready) => {
                    if !ready && r.gameplay_ready {
                        r.minimap_session = r.minimap_session.wrapping_add(1);
                    }
                    r.gameplay_ready = ready;
                    if !ready {
                        r.compass = None;
                        r.raid = None;
                        r.raid_reading = None;
                    }
                    if menu || !ready {
                        r.minimap_sample = None;
                    }
                    r.menu = Some((menu, at));
                }
                Update::Raid(reading) => {
                    use starrupture_observation_model::overlay_stream::RaidReading;
                    r.raid_reading = Some(reading);
                    match reading {
                        RaidReading::Sample(sample) => r.raid = Some(sample),
                        RaidReading::FirstUpgradeRequired | RaidReading::NoEstimate => {
                            r.raid = None
                        }
                        RaidReading::ReadFailed => {}
                    }
                }
                Update::World(value) => {
                    r.no_world = false;
                    r.value = Some(value);
                }
                Update::WaveUnavailable => r.value = None,
                Update::NoWorld => {
                    r.minimap_session = r.minimap_session.wrapping_add(1);
                    r.no_world = true;
                    r.gameplay_ready = false;
                    r.connection.unavailable();
                    r.menu = None;
                    r.value = None;
                    r.compass = None;
                    r.minimap_sample = None;
                    r.raid = None;
                    r.raid_reading = None;
                    eprintln!("No local gameplay world loaded; overlay hidden.");
                }
                Update::Unavailable(reason) => {
                    r.minimap_session = r.minimap_session.wrapping_add(1);
                    r.no_world = false;
                    r.gameplay_ready = false;
                    r.connection.unavailable();
                    eprintln!("Live observation unavailable: {reason}");
                    r.menu = None;
                    r.value = None;
                    r.compass = None;
                    r.minimap_sample = None;
                    r.raid = None;
                    r.raid_reading = None;
                }
            }
            drop(r);
            if !stop.is_requested() {
                // SAFETY: Only scalar event data/IDs are queued to the retained UI HWND; no pointer
                // to a Rust stack value or borrow crosses the asynchronous message boundary.
                unsafe {
                    PostMessageW(
                        window as HWND,
                        if compass_only {
                            COMPASS_READY
                        } else {
                            READING_READY
                        },
                        0,
                        0,
                    );
                }
            }
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::stream_client::run_with_features(
                config,
                stop.clone(),
                &publish,
                starrupture_overlay_reader::overlay_stream::Features {
                    wave: features.wave,
                    raid: features.raid,
                    tracker,
                    setup,
                    navigation: (features.compass || features.minimap).then_some(navigation),
                },
            )
        }));
        match result {
            Ok(Ok(stats)) => eprintln!("Embedded reader stopped: {stats:?}"),
            Ok(Err(error)) => {
                eprintln!("Embedded reader unavailable: {error}");
                publish(Update::Unavailable(error));
            }
            Err(_) => publish(Update::Unavailable("Read-only worker failed; no fallback".into())),
        }
        eprintln!("Overlay reader joined; no reads remain in flight.");
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_layout_is_independent_of_simulation_pause_and_unknown_preserves_position() {
        let open = PauseState {
            menu_open: true,
            paused: Some(false),
            ..PauseState::default()
        };
        let closed = PauseState {
            menu_open: false,
            paused: None,
            ..PauseState::default()
        };
        assert!(pause_menu_layout(Some(&open), false));
        assert!(!pause_menu_layout(Some(&closed), true));
        assert!(pause_menu_layout(None, true));
        assert!(!pause_menu_layout(None, false));
    }
}
