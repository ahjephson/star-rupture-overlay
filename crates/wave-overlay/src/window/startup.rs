//! Launch feedback lives on the UI thread and uses the existing tray icon.
use super::*;
use crate::{
    desktop::panel,
    dialogs::updates::{self, UpdateCheck},
};
use semver::Version;
use std::{cmp::Ordering, fs, path::PathBuf, time::SystemTime};

const MIN_SPLASH_TIME: Duration = Duration::from_millis(800);
const STARTUP_LIMIT: Duration = Duration::from_secs(3);
const DAILY_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const BUSY_RETRY: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Startup {
    began: Option<Instant>,
    splash: Option<Splash>,
    update_check: Option<(UpdateCheck, bool)>,
    update_stamp: Option<PathBuf>,
    next_daily_check: Option<Instant>,
    last_notified: Option<Version>,
    pending_ready: bool,
    notification_action: Option<NotificationAction>,
}

pub(super) enum NotificationAction {
    LaunchGame,
    ViewRelease(Version),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Readiness {
    Checking,
    Connecting,
    Waiting,
    Attached,
    FeaturesDisabled,
    Unsupported,
}

impl Readiness {
    fn from_connection(connection: &Connection) -> Self {
        use crate::connection::GameStatus;
        match connection.status {
            GameStatus::Unknown => Self::Checking,
            GameStatus::Waiting => Self::Waiting,
            GameStatus::FeaturesDisabled {
                ..
            } => Self::FeaturesDisabled,
            GameStatus::Running {
                supported: false,
                ..
            } => Self::Unsupported,
            GameStatus::Running {
                ..
            } if connection.connected => Self::Attached,
            GameStatus::Running {
                ..
            } => Self::Connecting,
        }
    }

    fn terminal(self) -> bool {
        !matches!(self, Self::Checking | Self::Connecting)
    }

    fn startup_complete(self, elapsed: Duration, splash_visible: bool) -> bool {
        elapsed >= STARTUP_LIMIT
            || (self.terminal() && (!splash_visible || elapsed >= MIN_SPLASH_TIME))
    }

    fn splash_status(self) -> &'static str {
        match self {
            Self::Checking => "Starting overlay…",
            Self::Connecting => "Connecting to StarRupture…",
            Self::Attached => "Connected to StarRupture",
            Self::Waiting => "Waiting for StarRupture",
            Self::FeaturesDisabled => "Overlay ready",
            Self::Unsupported => "Unsupported game build",
        }
    }

    fn notification(self, starting_game: bool) -> (&'static str, &'static str, u32, bool) {
        let status = match self {
            Self::Checking => "Checking StarRupture status.",
            Self::Connecting => "StarRupture detected. Connecting in the background.",
            Self::Waiting if starting_game => "Waiting for StarRupture to start.",
            Self::Waiting => {
                return (
                    "StarRupture Overlay ready",
                    "Waiting for StarRupture. Click this notification to start the game.",
                    NIIF_USER,
                    true,
                );
            }
            Self::Attached => return ("", "Connected to StarRupture", NIIF_NONE, false),
            Self::FeaturesDisabled => "HUD features can be enabled in Settings.",
            Self::Unsupported => {
                return (
                    "StarRupture Overlay needs attention",
                    "This StarRupture build is unsupported. Open About for compatibility details.",
                    NIIF_WARNING,
                    false,
                );
            }
        };
        ("StarRupture Overlay ready", status, NIIF_USER, false)
    }
}

impl Startup {
    pub fn start(&mut self, show_splash: bool, check_updates: bool, update_stamp: PathBuf) {
        self.update_stamp = Some(update_stamp);
        if show_splash {
            self.splash = Splash::open(true);
            self.began = Some(Instant::now());
        }
        if check_updates {
            self.begin_update_check(true, Instant::now());
        }
    }

    fn begin_update_check(&mut self, at_startup: bool, now: Instant) {
        let delay = match UpdateCheck::start() {
            Ok(Some(check)) => {
                self.update_check = Some((check, at_startup));
                if let Some(stamp) = &self.update_stamp
                    && let Some(parent) = stamp.parent()
                    && let Err(error) =
                        fs::create_dir_all(parent).and_then(|()| fs::write(stamp, b"1"))
                {
                    eprintln!("Could not record the automatic update check: {error}");
                }
                DAILY_INTERVAL
            }
            Ok(None) => BUSY_RETRY,
            Err(error) => {
                eprintln!("Could not start automatic update check: {error}");
                BUSY_RETRY
            }
        };
        self.next_daily_check = Some(now + delay);
    }

    pub fn take_notification_action(&mut self) -> Option<NotificationAction> {
        self.notification_action.take()
    }

    pub fn update(
        &mut self,
        owner: HWND,
        connection: &Connection,
        preferences: Preferences,
        starting_game: bool,
    ) {
        if let Some(began) = self.began {
            let elapsed = began.elapsed();
            let readiness = Readiness::from_connection(connection);
            if !readiness.startup_complete(elapsed, self.splash.is_some()) {
                if let Some(splash) = &self.splash {
                    splash.update(readiness, elapsed);
                }
                return;
            }
            self.began = None;
            self.splash = None;
            self.pending_ready = preferences.startup_notification;
        }
        if preferences.check_updates_daily && self.update_check.is_none() {
            let now = Instant::now();
            let due = *self.next_daily_check.get_or_insert_with(|| {
                let last = self
                    .update_stamp
                    .as_ref()
                    .and_then(|stamp| fs::metadata(stamp).ok()?.modified().ok());
                now + until_daily_check(last, SystemTime::now())
            });
            if now >= due {
                self.begin_update_check(false, now);
            }
        }
        if let Some((check, at_startup)) = &self.update_check {
            if (*at_startup && preferences.check_updates_on_startup)
                || (!at_startup && preferences.check_updates_daily)
            {
                let Some(result) = check.poll() else {
                    return;
                };
                let newer = result.and_then(|version| {
                    Ok((updates::compare_installed(&version)? == Ordering::Less).then_some(version))
                });
                match newer {
                    Ok(Some(version))
                        if self.last_notified.as_ref() != Some(&version)
                            && notify(
                                owner,
                                "StarRupture Overlay update available",
                                &format!(
                                    "Version {version} is available. Click to view the release notes."
                                ),
                                NIIF_USER,
                            ) =>
                    {
                        self.pending_ready = false;
                        self.last_notified = Some(version.clone());
                        self.notification_action = Some(NotificationAction::ViewRelease(version));
                    }
                    Err(error) => eprintln!("Could not check for updates automatically: {error:#}"),
                    _ => {}
                }
            }
            self.update_check = None;
        }
        if std::mem::take(&mut self.pending_ready) && preferences.startup_notification {
            let (title, message, flags, launches_game) =
                Readiness::from_connection(connection).notification(starting_game);
            if flags != NIIF_NONE && notify(owner, title, message, flags) && launches_game {
                self.notification_action = Some(NotificationAction::LaunchGame);
            }
        }
    }
}

fn until_daily_check(last: Option<SystemTime>, now: SystemTime) -> Duration {
    last.and_then(|last| now.duration_since(last).ok())
        .map_or(Duration::ZERO, |elapsed| DAILY_INTERVAL.saturating_sub(elapsed))
}

fn notify(owner: HWND, title: &str, message: &str, flags: u32) -> bool {
    let mut icon = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: owner,
        uID: 1,
        uFlags: NIF_INFO,
        dwInfoFlags: flags | NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME,
        ..Default::default()
    };
    for (dest, source) in icon.szInfoTitle.iter_mut().zip(title.encode_utf16()) {
        *dest = source;
    }
    for (dest, source) in icon.szInfo.iter_mut().zip(message.encode_utf16()) {
        *dest = source;
    }
    // SAFETY: The initialized message belongs to the owner's existing tray icon.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &icon) != 0 }
}

const WIDTH: i32 = 420;
const HEIGHT: i32 = 260;

struct Art {
    dpi: Cell<i32>,
    icon: Cell<HICON>,
    text: Cell<Readiness>,
    step: Cell<u32>,
    animate: bool,
    fonts: Cell<[HFONT; 2]>,
}

impl Art {
    fn px(&self, n: i32) -> i32 {
        (n * self.dpi.get() + 48) / 96
    }
}

struct Splash {
    window: HWND,
    art: Box<Art>,
}
impl Splash {
    fn open(visible: bool) -> Option<Self> {
        let class = wide("StarRuptureOverlayStartup");
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut animate = 0i32;
        // SAFETY: These queries write initialized local values and register only our own callback.
        unsafe {
            if GetMonitorInfoW(
                MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY),
                &mut monitor,
            ) == 0
            {
                return None;
            }
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                (&mut animate as *mut i32).cast(),
                0,
            );
            let module = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(splash_proc),
                hInstance: module,
                lpszClassName: class.as_ptr(),
                ..Default::default()
            };
            if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return None;
            }
            let art = Box::new(Art {
                dpi: Cell::new(96),
                icon: Cell::new(std::ptr::null_mut()),
                text: Cell::new(Readiness::Checking),
                step: Cell::new(0),
                animate: animate != 0,
                fonts: Cell::new([std::ptr::null_mut(); 2]),
            });
            let work = monitor.rcWork;
            let x = (work.left + work.right) / 2;
            let y = (work.top + work.bottom) / 2;
            let window = CreateWindowExW(
                crate::stacking::EXTENDED_STYLE,
                class.as_ptr(),
                wide("Starting StarRupture Overlay").as_ptr(),
                WS_POPUP,
                x,
                y,
                1,
                1,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                module,
                (&*art as *const Art).cast(),
            );
            if window.is_null() {
                return None;
            }
            let splash = Self {
                window,
                art,
            };
            splash.art.dpi.set(GetDpiForWindow(window).max(96) as i32);
            let width = splash.art.px(WIDTH);
            let height = splash.art.px(HEIGHT);
            let icon_size = splash.art.px(120);
            splash.art.icon.set(crate::icons::load(icon_size, icon_size).ok()?);
            let family = wide(panel::FONT_FAMILY);
            splash.art.fonts.set([(24, 600), (15, 400)].map(|(size, weight)| {
                CreateFontW(
                    -splash.art.px(size),
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    0,
                    0,
                    ANTIALIASED_QUALITY as u32,
                    0,
                    family.as_ptr(),
                )
            }));
            let points = shell_points(&splash.art);
            let region = CreatePolygonRgn(points.as_ptr(), points.len() as i32, WINDING);
            if region.is_null() {
                return None;
            }
            // Windows takes ownership only when the region is applied successfully.
            if SetWindowRgn(window, region, 0) == 0 {
                DeleteObject(region);
                return None;
            }
            if SetLayeredWindowAttributes(window, 0, 255, LWA_ALPHA) == 0
                || SetWindowPos(
                    window,
                    HWND_TOPMOST,
                    x - width / 2,
                    y - height / 2,
                    width,
                    height,
                    SWP_NOACTIVATE
                        | if visible {
                            SWP_SHOWWINDOW
                        } else {
                            0
                        },
                ) == 0
            {
                return None;
            }
            // Paint before starting the minimum display interval. The window stays non-activating.
            UpdateWindow(window);
            Some(splash)
        }
    }

    fn update(&self, readiness: Readiness, elapsed: Duration) {
        let changed = self.art.text.replace(readiness) != readiness;
        let step = if self.art.animate {
            (elapsed.as_millis() / 100 % 12) as u32
        } else {
            0
        };
        if self.art.step.replace(step) != step || changed {
            // SAFETY: Repaint is queued for the retained app-owned splash window.
            unsafe { InvalidateRect(self.window, std::ptr::null(), 0) };
        }
    }
}
impl Drop for Splash {
    fn drop(&mut self) {
        // SAFETY: The owned window is destroyed before its callback state is freed.
        unsafe {
            DestroyWindow(self.window);
            for font in self.art.fonts.get().into_iter().filter(|font| !font.is_null()) {
                DeleteObject(font);
            }
        }
    }
}

unsafe extern "system" fn splash_proc(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: The creation data and retained Art belong to this owned window. Paint DCs,
    // bitmap and other GDI objects are used synchronously and then released.
    unsafe {
        match message {
            WM_NCCREATE => {
                let create = &*(l as *const CREATESTRUCTW);
                SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize);
                1
            }
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            WM_ERASEBKGND => 1,
            WM_PRINT | WM_PRINTCLIENT if w != 0 => {
                if let Some(art) = (GetWindowLongPtrW(window, GWLP_USERDATA) as *const Art).as_ref()
                {
                    paint_splash(w as HDC, art);
                }
                0
            }
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(window, &mut paint);
                let art = (GetWindowLongPtrW(window, GWLP_USERDATA) as *const Art).as_ref();
                if let Some(art) = art {
                    let width = art.px(WIDTH);
                    let height = art.px(HEIGHT);
                    let buffer = CreateCompatibleDC(dc);
                    let bitmap = CreateCompatibleBitmap(dc, width, height);
                    if !buffer.is_null() && !bitmap.is_null() {
                        let previous = SelectObject(buffer, bitmap);
                        paint_splash(buffer, art);
                        BitBlt(dc, 0, 0, width, height, buffer, 0, 0, SRCCOPY);
                        SelectObject(buffer, previous);
                    } else {
                        paint_splash(dc, art);
                    }
                    DeleteObject(bitmap);
                    DeleteDC(buffer);
                }
                EndPaint(window, &paint);
                0
            }
            _ => DefWindowProcW(window, message, w, l),
        }
    }
}

pub(super) fn capture(directory: &std::path::Path) -> Result<()> {
    let splash = Splash::open(false).ok_or("Could not create diagnostic splash window")?;
    let first = directory.join("startup.bmp");
    splash.update(Readiness::Waiting, Duration::from_millis(200));
    crate::dialogs::capture(splash.window, &first)?;
    if splash.art.animate {
        let next = directory.join("startup-next.bmp");
        splash.update(Readiness::Waiting, Duration::from_millis(700));
        crate::dialogs::capture(splash.window, &next)?;
        if std::fs::read(first)? == std::fs::read(next)? {
            return Err("Splash animation did not advance after startup readiness".into());
        }
        println!("Splash animation advanced across two rendered frames after startup readiness.");
    } else {
        println!("Windows animation preference disables splash motion.");
    }
    Ok(())
}

fn shell_points(art: &Art) -> [POINT; 7] {
    panel::frame_points([art.px(WIDTH) + 1, art.px(HEIGHT) + 1], art.px(270), art.px(17))
}

/// # Safety
/// The supplied DC is live on the splash's UI thread.
unsafe fn paint_splash(dc: HDC, art: &Art) {
    let px = |value| art.px(value);
    let rect = |x, y, r, b| RECT {
        left: px(x),
        top: px(y),
        right: px(r),
        bottom: px(b),
    };
    let status = art.text.get().splash_status();
    // SAFETY: Brushes, pens and fonts stay live while borrowed by the DC. Selected objects
    // are restored before deletion, and text buffers stay live through each DrawTextW call.
    unsafe {
        let saved = SaveDC(dc);
        if saved == 0 {
            return;
        }
        panel::fill(dc, &rect(0, 0, WIDTH, HEIGHT), panel::OUTSIDE);
        panel::polygon(dc, &shell_points(art), panel::FRAME, panel::FRAME);
        panel::fill(dc, &rect(1, 43, WIDTH - 1, 205), panel::BODY);
        for y in [43, 205] {
            let mut divider = rect(1, y, WIDTH - 1, y + 1);
            divider.bottom = divider.top + 1;
            panel::fill(dc, &divider, panel::RULE);
        }
        let frame = panel::frame_points([px(WIDTH) - 2, px(HEIGHT) - 2], px(270) - 1, px(17) - 1);
        let [a, b, c, d, e, f, g] = frame.map(|p| POINT {
            x: p.x + 1,
            y: p.y + 1,
        });
        let outline = [a, b, c, d, e, f, g, a];
        SelectObject(dc, GetStockObject(DC_PEN));
        SetDCPenColor(dc, panel::EDGE);
        Polyline(dc, outline.as_ptr(), outline.len() as i32);
        let icon_size = px(120);
        DrawIconEx(
            dc,
            px(150),
            px(64),
            art.icon.get(),
            icon_size,
            icon_size,
            0,
            std::ptr::null_mut(),
            DI_NORMAL,
        );
        // Readiness can arrive before the minimum splash interval finishes.
        // Keep animating for the visible lifetime of the splash.
        if art.animate {
            let angle = f64::from(art.step.get()) * std::f64::consts::TAU / 12.0;
            let point = |offset: f64| {
                (
                    px(210 + (72.0 * (angle + offset).cos()).round() as i32),
                    px(124 + (72.0 * (angle + offset).sin()).round() as i32),
                )
            };
            let (x1, y1) = point(0.0);
            let (x2, y2) = point(-0.5);
            let colour = if art.step.get() < 6 {
                panel::AMBER
            } else {
                panel::CYAN
            };
            let pen = CreatePen(PS_SOLID, px(1).max(1), colour);
            if !pen.is_null() {
                let previous = SelectObject(dc, pen);
                Arc(dc, px(138), px(52), px(282), px(196), x1, y1, x2, y2);
                SelectObject(dc, previous);
                DeleteObject(pen);
            }
        }
        SetBkMode(dc, TRANSPARENT as i32);
        for ((value, mut bounds, colour, align), font) in [
            ("StarRupture Overlay", rect(19, 4, 269, 36), panel::INK, DT_LEFT),
            (status, rect(16, 212, 404, 236), panel::MUTED, DT_CENTER),
        ]
        .into_iter()
        .zip(art.fonts.get())
        {
            if font.is_null() {
                continue;
            }
            let previous = SelectObject(dc, font);
            let value = wide(value);
            SetTextColor(dc, colour);
            DrawTextW(
                dc,
                value.as_ptr(),
                -1,
                &mut bounds,
                align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(dc, previous);
        }
        RestoreDC(dc, saved);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_checks_respect_the_last_attempt_across_restarts() {
        let now = SystemTime::UNIX_EPOCH + 4 * DAILY_INTERVAL;
        assert_eq!(until_daily_check(None, now), Duration::ZERO);
        assert_eq!(until_daily_check(Some(now), now), DAILY_INTERVAL);
        assert_eq!(
            until_daily_check(Some(now - Duration::from_secs(60)), now),
            DAILY_INTERVAL - Duration::from_secs(60)
        );
        assert_eq!(until_daily_check(Some(now - DAILY_INTERVAL), now), Duration::ZERO);
        assert_eq!(until_daily_check(Some(now + DAILY_INTERVAL), now), Duration::ZERO);
    }

    #[test]
    fn fast_launch_keeps_a_rendered_splash_readable_without_delaying_a_missing_splash() {
        let fast = Duration::from_millis(20);
        for ready in [Readiness::Waiting, Readiness::Attached] {
            assert!(!ready.startup_complete(fast, true));
            assert!(ready.startup_complete(MIN_SPLASH_TIME, true));
            assert!(ready.startup_complete(fast, false));
        }
        assert!(!Readiness::Connecting.startup_complete(MIN_SPLASH_TIME, true));
        assert!(Readiness::Connecting.startup_complete(STARTUP_LIMIT, true));
    }

    #[test]
    fn connection_status_controls_the_one_time_startup_outcome() {
        use crate::connection::GameStatus;
        let mut connection = Connection::default();
        assert!(!Readiness::from_connection(&connection).terminal());
        connection.update(GameStatus::Waiting);
        assert_eq!(Readiness::from_connection(&connection), Readiness::Waiting);
        connection.update(GameStatus::Running {
            pid: 42,
            creation_ticks: 123,
            details: Default::default(),
            executable: "StarRupture.exe".into(),
            supported: false,
        });
        assert_eq!(Readiness::from_connection(&connection), Readiness::Unsupported);
        connection.update(GameStatus::Running {
            pid: 42,
            creation_ticks: 123,
            details: Default::default(),
            executable: "StarRupture.exe".into(),
            supported: true,
        });
        assert_eq!(Readiness::from_connection(&connection), Readiness::Connecting);
        connection.ready(42);
        let attached = Readiness::from_connection(&connection);
        assert_eq!(attached, Readiness::Attached);
        assert_eq!(
            attached.notification(false),
            ("", "Connected to StarRupture", NIIF_NONE, false)
        );
        assert_eq!(
            Readiness::Waiting.notification(false),
            (
                "StarRupture Overlay ready",
                "Waiting for StarRupture. Click this notification to start the game.",
                NIIF_USER,
                true,
            )
        );
        assert_eq!(
            Readiness::Waiting.notification(true),
            ("StarRupture Overlay ready", "Waiting for StarRupture to start.", NIIF_USER, false)
        );
        assert_eq!(
            Readiness::Unsupported.notification(false),
            (
                "StarRupture Overlay needs attention",
                "This StarRupture build is unsupported. Open About for compatibility details.",
                NIIF_WARNING,
                false,
            )
        );
    }
}
