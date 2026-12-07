use super::{
    backdrop::{Backdrop, Cursor},
    banner::Banner,
    rail_tip,
    window::Window,
};
use crate::preferences::{CodexShortcut, RailTooltipSettings};
use anyhow::{Result, ensure};
use starrupture_assets::codex::{Prepared, Store};
use starrupture_observation_model::shutdown::StopSignal;
use starrupture_overlay_reader::{
    codex::{Progress, RailObservation, RailOptions, RailStatus},
    recipe::Tracker,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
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
}

struct Worker {
    pid: u32,
    stop: Arc<StopSignal>,
    thread: Option<JoinHandle<()>>,
    latest: Arc<Mutex<Option<Observation>>>,
    rail_options: Arc<Mutex<Option<RailOptions>>>,
}

impl Worker {
    fn start(directory: PathBuf, pid: u32, rail_options: Option<RailOptions>) -> Result<Self> {
        let stop = Arc::new(StopSignal::default());
        let latest = Arc::new(Mutex::new(None));
        let worker_stop = stop.clone();
        let worker_latest = latest.clone();
        let rail_options = Arc::new(Mutex::new(rail_options));
        let worker_rail_options = rail_options.clone();
        let thread = std::thread::Builder::new().name("codex".into()).spawn(move || {
            if let Err(error) =
                run(&directory, pid, &worker_stop, &worker_latest, &worker_rail_options)
                && !worker_stop.is_requested()
            {
                eprintln!("Codex: {error:#}");
            }
        })?;
        Ok(Self {
            pid,
            stop,
            thread: Some(thread),
            latest,
            rail_options,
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
) -> Result<()> {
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
    let mut progress = None;
    let mut blocked = 0u64;
    let mut previous = true;
    starrupture_overlay_reader::codex::observe(
        directory,
        stop.clone(),
        Some(pid),
        &catalogue.catalogue.context,
        &super::pins::upgrade_recipes(&catalogue.catalogue),
        || *rail_options.lock().unwrap_or_else(|e| e.into_inner()),
        |gameplay, sample, rail, corporation_progress| {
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
            }
        }
    }

    fn session(&mut self, game: HWND, pid: u32, rail_options: Option<RailOptions>) {
        if self.game != game || self.pid != pid {
            self.close();
            self.window = None;
            self.retry = None;
            self.attempts = 0;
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
        if self.worker.as_ref().is_some_and(Worker::finished) {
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
        if self.open && self.window.as_ref().is_some_and(|window| !window.visible()) {
            self.close();
        }
        if let Some(window) = &mut self.window
            && self.open
        {
            if let Some(backdrop) = &mut self.backdrop {
                backdrop.resize(game);
                if crate::compass::focused(game) {
                    crate::stacking::follow_game(backdrop.hwnd, game);
                }
            }
            window.follow_focus(game);
            window.update(progress.clone());
            window.pins(tracker.as_ref(), pid);
        }
        let pin_request = self.requested_item.is_some() && codex_enabled;
        // SAFETY: Foreground is borrowed only to validate this explicit click request.
        let codex_focused = self.open && unsafe { GetForegroundWindow() } == self.window_handle();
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
            self.opened_from_pin = item.is_some();
            self.backdrop = Backdrop::open(game, cursor.clone());
            if self.backdrop.is_none() {
                return;
            }
            if self.window.as_ref().is_some_and(|window| !window.matches_game_scale(game)) {
                self.window = None;
            }
            if let Some(window) = &mut self.window {
                window.update(progress);
                if let Some(item) = &item {
                    window.open_item(item, false);
                }
                window.pins(tracker.as_ref(), pid);
                window.show(game);
            } else {
                match Window::open(game, reading.catalogue, progress, cursor, item) {
                    Ok(mut window) => {
                        window.pins(tracker.as_ref(), pid);
                        self.window = Some(window);
                    }
                    Err(error) => {
                        eprintln!("Codex: {error:#}");
                        self.backdrop = None;
                        return;
                    }
                }
            }
            if let (Some(backdrop), Some(window)) = (&self.backdrop, &self.window) {
                backdrop.bind_codex(window.hwnd);
            }
            self.open = true;
            eprintln!("Codex opened in {} ms.", requested.elapsed().as_millis());
        }
    }

    pub fn request_item(&mut self, item: String) {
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
