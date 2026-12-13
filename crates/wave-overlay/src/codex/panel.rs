use super::{
    backdrop::{Backdrop, Cursor, fullscreen_configured},
    banner::Banner,
    rail_tip,
    window::Window,
};
use crate::preferences::{CodexShortcut, RailTooltipSettings};
use anyhow::{Result, ensure};
use starrupture_assets::codex::{Prepared, Store};
use starrupture_observation_model::shutdown::StopSignal;
use starrupture_overlay_reader::{
    codex::{Progress, RailAvailability, RailObservation, RailOptions, RailStatus},
    recipe::Tracker,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub(crate) const HOTKEY: usize = 1492;

#[derive(Clone)]
struct Observation {
    at: Instant,
    blocked: u64,
    gameplay: bool,
    catalogue: Arc<Prepared>,
    progress: Option<Arc<Progress>>,
    rail: Option<RailObservation>,
    rail_availability: RailAvailability,
}

struct Worker {
    pid: u32,
    stop: Arc<StopSignal>,
    thread: Option<JoinHandle<()>>,
    latest: Arc<Mutex<Option<Observation>>>,
    rail_options: Arc<Mutex<Option<RailOptions>>>,
    discovery_requested: Arc<AtomicBool>,
    diagnostics: Arc<Mutex<CodexDiagnostic>>,
}

#[derive(Clone, Copy, Default)]
enum CodexDiagnostic {
    #[default]
    Waiting,
    Preparing,
    CatalogueFailed,
    WaitingForProgress,
    ProgressFailed,
}

impl Worker {
    fn start(directory: PathBuf, pid: u32, rail_options: Option<RailOptions>) -> Result<Self> {
        let stop = Arc::new(StopSignal::default());
        let latest = Arc::new(Mutex::new(None));
        let worker_stop = stop.clone();
        let worker_latest = latest.clone();
        let rail_options = Arc::new(Mutex::new(rail_options));
        let worker_rail_options = rail_options.clone();
        let discovery_requested = Arc::new(AtomicBool::new(true));
        let worker_discovery = discovery_requested.clone();
        let diagnostics = Arc::new(Mutex::new(CodexDiagnostic::Preparing));
        let worker_diagnostics = diagnostics.clone();
        let thread = std::thread::Builder::new().name("codex".into()).spawn(move || {
            if let Err(error) = run(
                &directory,
                pid,
                &worker_stop,
                &worker_latest,
                &worker_rail_options,
                (&worker_discovery, &worker_diagnostics),
            ) && !worker_stop.is_requested()
            {
                let mut state =
                    worker_diagnostics.lock().unwrap_or_else(|error| error.into_inner());
                *state = if matches!(*state, CodexDiagnostic::Preparing) {
                    CodexDiagnostic::CatalogueFailed
                } else {
                    CodexDiagnostic::ProgressFailed
                };
                eprintln!("Codex: {error:#}");
            }
        })?;
        Ok(Self {
            pid,
            stop,
            thread: Some(thread),
            latest,
            rail_options,
            discovery_requested,
            diagnostics,
        })
    }

    fn finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

fn run(
    directory: &Path,
    pid: u32,
    stop: &Arc<StopSignal>,
    latest: &Mutex<Option<Observation>>,
    rail_options: &Mutex<Option<RailOptions>>,
    support: (&AtomicBool, &Mutex<CodexDiagnostic>),
) -> Result<()> {
    let (discovery_requested, diagnostics) = support;
    let started = Instant::now();
    let store = Store::new(directory.join("catalogue"));
    let catalogue = Arc::new(starrupture_overlay_reader::codex::prepare(
        directory,
        stop.clone(),
        |paks, context| store.lookup(paks, context),
        |paks, context, mappings, stop| {
            super::build(directory, &store, paks, context, mappings, stop)
        },
    )?);
    ensure!(!stop.is_requested(), "Codex preparation cancelled");
    eprintln!("Codex catalogue prepared in {} ms.", started.elapsed().as_millis());
    *diagnostics.lock().unwrap_or_else(|error| error.into_inner()) =
        CodexDiagnostic::WaitingForProgress;
    let mut progress = None;
    let mut blocked = 0u64;
    let mut previous = true;
    starrupture_overlay_reader::codex::observe(
        directory,
        stop.clone(),
        Some(pid),
        &catalogue.catalogue.context,
        &super::pins::upgrade_recipes(&catalogue.catalogue),
        |gameplay| {
            (
                *rail_options.lock().unwrap_or_else(|e| e.into_inner()),
                gameplay && discovery_requested.swap(false, Ordering::Relaxed),
            )
        },
        |gameplay, sample, rail, corporation_progress, rail_availability| {
            if !gameplay && previous {
                blocked = blocked.wrapping_add(1);
            }
            previous = gameplay;
            if let Some(sample) = sample
                && progress.as_deref() != Some(&sample)
            {
                progress = Some(Arc::new(sample));
            }
            if let Some(sample) = corporation_progress
                && let Some(progress) = &mut progress
                && (progress.corporations != sample.levels
                    || progress.corporation_reputation != sample.reputation)
            {
                let progress = Arc::make_mut(progress);
                progress.corporations = sample.levels;
                progress.corporation_reputation = sample.reputation;
            }
            let observation = Observation {
                at: Instant::now(),
                blocked,
                gameplay,
                catalogue: catalogue.clone(),
                progress: progress.clone(),
                rail,
                rail_availability,
            };
            *latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(observation);
        },
    )
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.request();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Default)]
pub(crate) struct Panel {
    cache: Option<PathBuf>,
    worker: Option<Worker>,
    window: Option<Window>,
    banner: Option<Banner>,
    rail_tip: Option<rail_tip::Window>,
    backdrop: Option<Backdrop>,
    requested: Option<Instant>,
    requested_item: Option<String>,
    open: bool,
    opened_from_pin: bool,
    registration: Option<CodexShortcut>,
    shortcut_failed: bool,
    window_failed: bool,
    last_failure: CodexDiagnostic,
    retry: Option<Instant>,
    attempts: u8,
    pid: u32,
    game: HWND,
    blocked: u64,
}

pub(crate) struct Visibility {
    pub visible: bool,
    pub paused: bool,
    pub codex_enabled: bool,
}

impl Panel {
    pub fn with_cache(cache: Option<PathBuf>) -> Self {
        Self {
            cache,
            ..Default::default()
        }
    }

    pub fn diagnostics(&self) -> (&'static str, &'static str) {
        let worker = self.worker.as_ref().filter(|worker| !worker.stop.is_requested());
        let phase = worker.map_or(self.last_failure, |worker| {
            *worker.diagnostics.lock().unwrap_or_else(|error| error.into_inner())
        });
        let observed = worker.and_then(|worker| {
            let latest = worker.latest.lock().unwrap_or_else(|error| error.into_inner());
            latest.as_ref().map(|reading| {
                (
                    reading.gameplay,
                    reading.progress.is_some(),
                    reading.at.elapsed(),
                    reading.rail_availability,
                )
            })
        });
        let codex = if self.open {
            "Open"
        } else if self.window_failed {
            "Could not open the Codex window"
        } else if self.shortcut_failed {
            "Windows could not register the Codex shortcut"
        } else {
            match observed {
                Some((false, ..)) => "Waiting for normal gameplay",
                Some((true, true, age, _)) if age <= Duration::from_secs(2) => {
                    "Ready to open with the configured shortcut"
                }
                _ => match phase {
                    CodexDiagnostic::Waiting => "Waiting for the Codex reader",
                    CodexDiagnostic::Preparing => "Preparing the Codex catalogue",
                    CodexDiagnostic::CatalogueFailed => "Could not prepare the Codex catalogue",
                    CodexDiagnostic::WaitingForProgress => {
                        "Catalogue ready. Waiting for live progress"
                    }
                    CodexDiagnostic::ProgressFailed => {
                        "Catalogue ready. Live progress reader stopped"
                    }
                },
            }
        };
        let rail = if self.rail_tip.is_some() {
            "Tooltip shown"
        } else {
            match observed.map(|(_, _, _, rail)| rail) {
                Some(RailAvailability::Ready) => "Ready. Aim at a rail to show its tooltip",
                Some(RailAvailability::LayoutUnavailable) => {
                    "Could not validate the rail layout for this game session"
                }
                Some(RailAvailability::WaitingForLayout) => "Waiting for a valid rail layout",
                Some(RailAvailability::WaitingForGameplay) => "Waiting for normal gameplay",
                None => match phase {
                    CodexDiagnostic::CatalogueFailed => {
                        "Could not prepare the catalogue used by the rail tooltip"
                    }
                    CodexDiagnostic::ProgressFailed => "The shared Codex and rail reader stopped",
                    _ => "Waiting for the shared Codex and rail reader",
                },
            }
        };
        (codex, rail)
    }

    pub fn pin_context(&self) -> Option<(Arc<Prepared>, Arc<Progress>)> {
        let worker = self.worker.as_ref().filter(|worker| !worker.stop.is_requested())?;
        let latest = worker.latest.lock().unwrap_or_else(|error| error.into_inner());
        let reading = latest.as_ref()?;
        (reading.at.elapsed() <= Duration::from_secs(2))
            .then(|| {
                reading
                    .progress
                    .as_ref()
                    .map(|progress| (reading.catalogue.clone(), progress.clone()))
            })
            .flatten()
    }
    pub fn window_handle(&self) -> HWND {
        self.window
            .as_ref()
            .filter(|_| self.open)
            .map_or(std::ptr::null_mut(), |window| window.hwnd)
    }

    pub fn backdrop(&self) -> HWND {
        self.backdrop.as_ref().map_or(std::ptr::null_mut(), |backdrop| backdrop.hwnd)
    }

    pub fn close(&mut self) {
        self.rail_tip = None;
        self.backdrop = None;
        self.banner = None;
        self.requested = None;
        self.requested_item = None;
        self.opened_from_pin = false;
        if self.open {
            if let Some(window) = &mut self.window {
                window.hide(self.game, self.pid);
            }
            self.open = false;
        }
    }

    fn register(&mut self, owner: HWND, requested: Option<CodexShortcut>) {
        if self.registration == requested {
            return;
        }
        if self.registration.take().is_some() {
            // SAFETY: This registration belongs to the supplied overlay HWND and its known ID.
            unsafe { UnregisterHotKey(owner, HOTKEY as i32) };
        }
        if let Some(shortcut) = requested {
            // SAFETY: This UI-thread hotkey uses scalar key data and the live overlay HWND.
            if unsafe {
                RegisterHotKey(
                    owner,
                    HOTKEY as i32,
                    u32::from(shortcut.modifiers) | MOD_NOREPEAT,
                    u32::from(shortcut.key),
                )
            } != 0
            {
                self.registration = Some(shortcut);
                self.shortcut_failed = false;
            } else {
                self.shortcut_failed = true;
            }
        }
    }

    fn session(&mut self, game: HWND, pid: u32, rail_options: Option<RailOptions>) {
        if self.game != game || self.pid != pid {
            self.close();
            self.window = None;
            self.retry = None;
            self.attempts = 0;
            self.shortcut_failed = false;
            self.window_failed = false;
            self.last_failure = CodexDiagnostic::Waiting;
            self.pid = pid;
            self.game = game;
            if let Some(worker) = &self.worker {
                worker.stop.request();
            }
        }
        if let Some(worker) = &self.worker
            && worker.pid != pid
        {
            worker.stop.request();
            self.close();
            self.window = None;
        }
        if let Some(worker) = self.worker.as_ref().filter(|worker| worker.finished()) {
            if !worker.stop.is_requested() {
                self.last_failure =
                    *worker.diagnostics.lock().unwrap_or_else(|error| error.into_inner());
            }
            self.close();
            self.window = None;
            self.worker = None;
            self.blocked = 0;
            self.retry = Some(Instant::now() + Duration::from_secs(2));
        }
        if pid != 0
            && !game.is_null()
            && self.worker.is_none()
            && self.attempts < 3
            && self.retry.is_none_or(|at| Instant::now() >= at)
            && let Some(cache) = self.cache.clone()
        {
            self.attempts += 1;
            match Worker::start(cache, pid, rail_options) {
                Ok(worker) => self.worker = Some(worker),
                Err(error) => {
                    eprintln!("Codex: {error:#}");
                    self.retry = Some(Instant::now() + Duration::from_secs(2));
                }
            }
        }
    }

    pub fn follow_rail(&self, game: HWND) {
        if let Some(rail) = &self.rail_tip {
            rail.follow(game);
        }
    }

    pub fn tick(
        &mut self,
        owner: HWND,
        session: (HWND, u32),
        shortcut: Option<CodexShortcut>,
        visibility: Visibility,
        inputs: (Option<Tracker>, Cursor),
        rail_settings: RailTooltipSettings,
    ) {
        let (game, pid) = session;
        let Visibility {
            visible,
            paused,
            codex_enabled,
        } = visibility;
        let (tracker, cursor) = inputs;
        let rail_options = rail_settings.enabled.then(|| RailOptions {
            delay: Duration::from_millis(u64::from(rail_settings.aim_delay_ms)),
            show_endpoint_names: rail_settings.show_endpoint_names,
        });
        self.session(game, pid, rail_options);
        if let Some(worker) = &self.worker {
            *worker.rail_options.lock().unwrap_or_else(|e| e.into_inner()) = rail_options;
        }
        if self.open
            && (!codex_enabled
                || (!self.opened_from_pin && shortcut.is_none())
                || self.window.as_ref().is_some_and(Window::close_requested))
        {
            self.close();
        }
        let focused = crate::compass::focused(game);
        let in_game = visible && !paused && focused && crate::compass::gameplay_cursor();
        self.register(
            owner,
            if in_game && !self.open {
                shortcut
            } else {
                None
            },
        );
        let pin_access = codex_enabled && (self.opened_from_pin || self.requested_item.is_some());
        if !visible || pid == 0 || (paused && !pin_access) {
            self.close();
            return;
        }
        let reading = self.worker.as_ref().and_then(|worker| {
            (!worker.stop.is_requested())
                .then(|| worker.latest.lock().unwrap_or_else(|e| e.into_inner()).clone())
                .flatten()
        });
        let Some(reading) = reading else {
            self.rail_tip = None;
            if self.open {
                self.close();
            }
            return;
        };
        self.attempts = 0;
        let entered_screen = reading.blocked != self.blocked;
        self.blocked = reading.blocked;
        if (entered_screen && self.requested_item.is_none())
            || (!reading.gameplay && !pin_access)
            || reading.at.elapsed() > Duration::from_secs(2)
        {
            self.close();
            return;
        }
        if !reading.gameplay
            || !rail_settings.enabled
            || self.open
            || (focused && !in_game)
            || (!rail_settings.show_diagnostics
                && self.rail_tip.as_ref().is_some_and(rail_tip::Window::is_diagnostic))
            || (!rail_settings.show_endpoint_names
                && self.rail_tip.as_ref().is_some_and(rail_tip::Window::is_detailed))
        {
            self.rail_tip = None;
        } else if focused
            && reading.at.elapsed() <= Duration::from_millis(350)
            && let Some(sample) = reading.rail
        {
            // Keep an already shown result through a missed refresh. The gameplay observation
            // above still expires after two seconds, and a fresh miss closes the tooltip.
            if Some(sample.options) == rail_options
                && let Some(source) = sample.status
                && (rail_settings.show_diagnostics || matches!(&source, RailStatus::Trace(_)))
            {
                rail_tip::update(
                    &mut self.rail_tip,
                    game,
                    reading.catalogue.clone(),
                    source,
                    rail_settings,
                );
            } else {
                self.rail_tip = None;
            }
        }
        let Some(progress) = reading.progress else {
            return;
        };
        // SAFETY: Foreground is borrowed only to inspect the focus of this pair of windows.
        let codex_focused = self.open && unsafe { GetForegroundWindow() } == self.window_handle();
        if self.open
            && let (Some(window), Some(backdrop)) = (&mut self.window, &mut self.backdrop)
        {
            backdrop.resize(game);
            if focused {
                if !crate::stacking::follow_game(backdrop.hwnd, game)
                    || !window.focus(game, backdrop.hwnd)
                {
                    self.close();
                    self.window_failed = true;
                    return;
                }
            } else if !codex_focused {
                crate::stacking::suspend_topmost_codex(window.hwnd, backdrop.hwnd);
            }
            window.update(progress.clone());
            window.pins(tracker.as_ref(), pid);
        }
        let pin_request = self.requested_item.is_some() && codex_enabled;
        if self.requested.is_some() && !(in_game || (pin_request && (focused || codex_focused))) {
            self.close();
            return;
        }
        if let Some(requested) = self.requested.take() {
            let item = self.requested_item.take();
            self.banner = None;
            self.register(owner, None);
            if self.open
                && let (Some(window), Some(item)) = (&mut self.window, &item)
            {
                window.open_item(item, true);
                return;
            }
            let opened_from_pin = item.is_some();
            if self.window.as_ref().is_some_and(|window| !window.matches_game_scale(game)) {
                self.window = None;
            }
            let window = match &mut self.window {
                Some(window) => {
                    window.update(progress);
                    if let Some(item) = &item {
                        window.open_item(item, false);
                    }
                    window
                }
                slot => {
                    match Window::new(game, reading.catalogue, progress, cursor.clone(), item) {
                        Ok(window) => slot.insert(window),
                        Err(error) => {
                            eprintln!("Codex: {error:#}");
                            self.window_failed = true;
                            return;
                        }
                    }
                }
            };
            window.pins(tracker.as_ref(), pid);
            let Some(backdrop) = Backdrop::open(game, cursor, fullscreen_configured()) else {
                self.window_failed = true;
                return;
            };
            if !window.show(game, backdrop.hwnd) {
                drop(backdrop);
                window.hide(game, pid);
                self.window_failed = true;
                return;
            }
            backdrop.bind_codex(window.hwnd);
            self.backdrop = Some(backdrop);
            self.opened_from_pin = opened_from_pin;
            self.window_failed = false;
            self.open = true;
            eprintln!("Codex opened in {} ms.", requested.elapsed().as_millis());
        }
    }

    pub fn request_item(&mut self, item: String) {
        if let Some(worker) = &self.worker {
            worker.discovery_requested.store(true, Ordering::Relaxed);
        }
        self.requested_item = Some(item);
        self.requested = Some(Instant::now());
    }

    pub fn pressed(&mut self, game: HWND, hotkey: isize) {
        let Some(shortcut) = self.registration else {
            return;
        };
        if ((hotkey >> 16) as u16) != shortcut.key
            || (hotkey as u16 & 7) != shortcut.modifiers
            || !crate::compass::focused(game)
            || !crate::compass::gameplay_cursor()
        {
            return;
        }
        if self.requested.is_some() {
            self.close();
        } else if let Some(worker) = &self.worker
            && !worker.stop.is_requested()
        {
            worker.discovery_requested.store(true, Ordering::Relaxed);
            self.requested = Some(Instant::now());
            if worker.latest.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
                self.banner = Banner::open(game);
            }
        }
    }

    pub fn translate(&mut self, message: &MSG) -> bool {
        let Some(window) = self.window.as_mut().filter(|_| self.open) else {
            return false;
        };
        if message.message == WM_KEYDOWN
            && matches!(message.wParam as u16, VK_ESCAPE | VK_TAB)
            && window.handles(message.hwnd)
        {
            self.close();
            return true;
        }
        window.key(message)
    }
}
