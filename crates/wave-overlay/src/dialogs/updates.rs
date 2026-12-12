//! Update checks for the portable and Microsoft Store builds.
mod store;
#[cfg(test)]
mod store_tests;

use super::{State, text};
use crate::desktop;
use anyhow::{Context, Result, bail, ensure};
use semver::Version;
use serde::Deserialize;
use std::{
    cell::RefCell,
    cmp::Ordering,
    ffi::c_void,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND,
    Networking::WinHttp::*,
    UI::{Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*},
};

pub(super) const PAGE: usize = 7;
pub(super) const CHECK: i32 = 232;
pub(super) const RELEASE: i32 = 233;
pub(super) const STATUS: i32 = 234;
pub(super) const INSTALLED: i32 = 235;
pub(super) const ON_STARTUP: i32 = 237;
pub(super) const DAILY: i32 = 238;
pub(super) const TIMER: usize = 1;
pub(super) const FIELDS: [i32; 7] = [CHECK, RELEASE, STATUS, INSTALLED, 236, ON_STARTUP, DAILY];
const HOST: &str = "api.github.com";
const LATEST: &str = "/repos/ahjephson/star-rupture-overlay/releases/latest";
const MAX_RESPONSE: usize = 256 * 1024;
const CHECK_LIMIT: Duration = Duration::from_secs(15);
const OFFLINE: &str = "Couldn’t check for updates. Check your connection and try again.";
static CHECK_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

pub(crate) struct UpdateCheck(CheckSource);

enum CheckSource {
    Portable {
        receiver: Receiver<Result<Version>>,
        deadline: Instant,
    },
    Store(store::Check),
}

pub(crate) enum UpdateResult {
    Current,
    Cancelled,
    Ahead(Version),
    Portable(Version),
    Store(store::Available),
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum UpdateNotice {
    Portable(Version),
    Store,
}

impl UpdateResult {
    pub(crate) fn notice(&self) -> Option<UpdateNotice> {
        match self {
            Self::Portable(version) => Some(UpdateNotice::Portable(version.clone())),
            Self::Store(_) => Some(UpdateNotice::Store),
            _ => None,
        }
    }
}

impl UpdateNotice {
    pub(crate) fn message(&self) -> String {
        match self {
            Self::Portable(version) => {
                format!("Version {version} is available. Click to view the release notes.")
            }
            Self::Store => {
                "A Microsoft Store update is available. Click to open Microsoft Store.".into()
            }
        }
    }

    pub(crate) fn open(&self, window: HWND) -> Result<()> {
        match self {
            Self::Portable(version) => open_release(window, version),
            Self::Store => store::open_listing(window),
        }
    }
}

enum UpdateAction {
    Portable(Version),
    Install(store::Available),
    OpenStore,
}

enum Pending {
    Check(UpdateCheck),
    Install(store::Installation),
}

#[derive(Default)]
pub(super) struct Updates {
    pending: RefCell<Option<Pending>>,
    available: RefCell<Option<UpdateAction>>,
}

impl Updates {
    pub(super) fn initialize(&self, window: HWND) {
        if store::is_store_install() {
            text(window, STATUS, "Updates are provided by Microsoft Store.");
        }
    }

    pub(super) fn start(&self, state: &State) {
        let window = state.window.get();
        if self.pending.borrow().is_some() || !start_timer(window) {
            return;
        }
        match UpdateCheck::start(window) {
            Ok(Some(check)) => self.begin(state, Pending::Check(check), "Checking for updates…"),
            Ok(None) => {
                stop_timer(window);
                text(window, STATUS, "An update check is already in progress.");
            }
            Err(error) => {
                stop_timer(window);
                self.check_failed(state, error);
            }
        }
    }

    fn begin(&self, state: &State, pending: Pending, message: &str) {
        let window = state.window.get();
        *self.pending.borrow_mut() = Some(pending);
        self.available.borrow_mut().take();
        self.refresh_visibility(state);
        text(window, STATUS, message);
        // SAFETY: The Settings dialog owns the button and this runs on its window thread.
        unsafe { EnableWindow(GetDlgItem(window, CHECK), 0) };
    }

    pub(super) fn poll(&self, state: &State) {
        let window = state.window.get();
        {
            let pending = self.pending.borrow();
            match pending.as_ref() {
                Some(Pending::Check(check)) => {
                    let Some(result) = check.poll() else {
                        return;
                    };
                    match result {
                        Ok(UpdateResult::Current) => text(window, STATUS, "You’re up to date."),
                        Ok(UpdateResult::Cancelled) => text(
                            window,
                            STATUS,
                            "The update check was cancelled. Check again to retry.",
                        ),
                        Ok(UpdateResult::Ahead(latest)) => text(
                            window,
                            STATUS,
                            &format!(
                                "This build is newer than the latest stable release ({latest})."
                            ),
                        ),
                        Ok(UpdateResult::Portable(latest)) => {
                            text(window, STATUS, &format!("Version {latest} is available."));
                            *self.available.borrow_mut() = Some(UpdateAction::Portable(latest));
                        }
                        Ok(UpdateResult::Store(available)) => {
                            text(window, STATUS, "A Microsoft Store update is available.");
                            *self.available.borrow_mut() = Some(UpdateAction::Install(available));
                        }
                        Err(error) => self.check_failed(state, error),
                    }
                }
                Some(Pending::Install(installation)) => {
                    let Some(result) = installation.poll() else {
                        return;
                    };
                    match result {
                        Ok(true) => text(window, STATUS, "Microsoft Store installed the update."),
                        Ok(false) => {
                            text(window, STATUS, "The update was cancelled. Check again to retry.")
                        }
                        Err(error) => self.install_failed(state, error),
                    }
                }
                None => return,
            }
        }
        self.pending.borrow_mut().take();
        stop_timer(window);
        // SAFETY: The Settings dialog owns the button and this runs on its window thread.
        unsafe { EnableWindow(GetDlgItem(window, CHECK), 1) };
        self.refresh_visibility(state);
    }

    pub(super) fn refresh_visibility(&self, state: &State) {
        let window = state.window.get();
        let available = self.available.borrow();
        if let Some(action) = available.as_ref() {
            text(
                window,
                RELEASE,
                match action {
                    UpdateAction::Portable(_) => "View release notes",
                    UpdateAction::Install(_) => "Install update",
                    UpdateAction::OpenStore => "Open Microsoft Store",
                },
            );
        }
        let visible = state.settings_page.get() == PAGE && available.is_some();
        // SAFETY: The action button belongs to the Settings dialog.
        unsafe {
            ShowWindow(
                GetDlgItem(window, RELEASE),
                if visible {
                    SW_SHOW
                } else {
                    SW_HIDE
                },
            )
        };
    }

    fn check_failed(&self, state: &State, error: anyhow::Error) {
        eprintln!("Could not check for updates: {error:#}");
        let window = state.window.get();
        if store::is_store_install() {
            text(window, STATUS, "Couldn’t check Microsoft Store for updates.");
            *self.available.borrow_mut() = Some(UpdateAction::OpenStore);
        } else {
            text(window, STATUS, OFFLINE);
        }
        self.refresh_visibility(state);
    }

    fn install_failed(&self, state: &State, error: anyhow::Error) {
        eprintln!("Could not install Microsoft Store update: {error:#}");
        text(state.window.get(), STATUS, "Couldn’t install the update here. Try Microsoft Store.");
        *self.available.borrow_mut() = Some(UpdateAction::OpenStore);
        self.refresh_visibility(state);
    }

    pub(super) fn act(&self, state: &State) {
        let window = state.window.get();
        let Some(action) = self.available.borrow_mut().take() else {
            return;
        };
        let result = match action {
            UpdateAction::Install(update) => {
                if !start_timer(window) {
                    *self.available.borrow_mut() = Some(UpdateAction::Install(update));
                    return;
                }
                self.refresh_visibility(state);
                // SAFETY: This disables an owned button on its window thread before requesting
                // Store UI. The store call does not run under a RefCell borrow.
                unsafe { EnableWindow(GetDlgItem(window, CHECK), 0) };
                match update.install() {
                    Ok(installation) => self.begin(
                        state,
                        Pending::Install(installation),
                        "Microsoft Store is downloading and installing the update…",
                    ),
                    Err(error) => {
                        stop_timer(window);
                        // SAFETY: The dialog still owns this button on the same thread.
                        unsafe { EnableWindow(GetDlgItem(window, CHECK), 1) };
                        self.install_failed(state, error);
                    }
                }
                return;
            }
            UpdateAction::Portable(ref version) => {
                (open_release(window, version), "Couldn’t open the release notes in your browser.")
            }
            UpdateAction::OpenStore => {
                (store::open_listing(window), "Couldn’t open Microsoft Store.")
            }
        };
        *self.available.borrow_mut() = Some(action);
        if let (Err(error), message) = result {
            eprintln!("{message} {error}");
            text(window, STATUS, message);
        }
    }
}

fn start_timer(window: HWND) -> bool {
    // SAFETY: The scalar timer is confined to the live Settings window.
    if unsafe { SetTimer(window, TIMER, 100, None) } != 0 {
        true
    } else {
        text(window, STATUS, OFFLINE);
        false
    }
}

fn stop_timer(window: HWND) {
    // SAFETY: This stops only the Settings dialog’s update timer.
    unsafe { KillTimer(window, TIMER) };
}

impl UpdateCheck {
    pub(crate) fn start(window: HWND) -> Result<Option<Self>> {
        if store::is_store_install() {
            return Ok(store::Check::start(window)?.map(|check| Self(CheckSource::Store(check))));
        }
        if CHECK_IN_PROGRESS.swap(true, Relaxed) {
            return Ok(None);
        }
        let (sender, receiver) = mpsc::channel();
        if let Err(error) =
            thread::Builder::new().name("overlay-update-check".into()).spawn(move || {
                let result = latest_stable();
                CHECK_IN_PROGRESS.store(false, Relaxed);
                let _ = sender.send(result);
            })
        {
            CHECK_IN_PROGRESS.store(false, Relaxed);
            return Err(error.into());
        }
        Ok(Some(Self(CheckSource::Portable {
            receiver,
            deadline: Instant::now() + CHECK_LIMIT,
        })))
    }

    pub(crate) fn poll(&self) -> Option<Result<UpdateResult>> {
        match &self.0 {
            CheckSource::Store(check) => check.poll().map(|result| {
                result.map(|outcome| match outcome {
                    store::CheckOutcome::Current => UpdateResult::Current,
                    store::CheckOutcome::Cancelled => UpdateResult::Cancelled,
                    store::CheckOutcome::Available(update) => UpdateResult::Store(update),
                })
            }),
            CheckSource::Portable {
                receiver,
                deadline,
            } => match receiver.try_recv() {
                Ok(result) => Some(result.and_then(|latest| {
                    let installed = Version::parse(env!("OVERLAY_APP_VERSION"))?;
                    Ok(match installed.cmp_precedence(&latest) {
                        Ordering::Less => UpdateResult::Portable(latest),
                        Ordering::Equal => UpdateResult::Current,
                        Ordering::Greater => UpdateResult::Ahead(latest),
                    })
                })),
                Err(TryRecvError::Empty) if Instant::now() < *deadline => None,
                Err(_) => Some(Err(anyhow::anyhow!("Update check did not finish in time"))),
            },
        }
    }
}

fn open_release(window: HWND, version: &Version) -> Result<()> {
    desktop::open(window, format!("{}/releases/tag/v{version}", env!("CARGO_PKG_REPOSITORY")))
}

struct Internet(*mut c_void);

impl Internet {
    fn new(handle: *mut c_void) -> std::io::Result<Self> {
        if handle.is_null() {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }
}

impl Drop for Internet {
    fn drop(&mut self) {
        // SAFETY: This guard owns a live WinHTTP handle and closes it exactly once.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn checked(success: i32) -> std::io::Result<()> {
    if success == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub(crate) fn latest_stable() -> Result<Version> {
    let agent = desktop::wide("StarRuptureOverlay");
    let host = desktop::wide(HOST);
    let path = desktop::wide(LATEST);
    let headers = desktop::wide("Accept: application/vnd.github+json\r\n");
    let disabled =
        WINHTTP_DISABLE_AUTHENTICATION | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS;
    let deadline = Instant::now() + CHECK_LIMIT;
    // SAFETY: All strings are terminated, no request body is supplied, and passed buffers
    // are writable for their declared length. Each handle stays on this worker thread.
    unsafe {
        let session = Internet::new(WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))
        .context("Starting WinHTTP")?;
        checked(WinHttpSetTimeouts(session.0, 4000, 4000, 4000, 4000))?;
        let connection = Internet::new(WinHttpConnect(session.0, host.as_ptr(), 443, 0))?;
        let request = Internet::new(WinHttpOpenRequest(
            connection.0,
            null(),
            path.as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        checked(WinHttpSetOption(
            request.0,
            WINHTTP_OPTION_DISABLE_FEATURE,
            (&raw const disabled).cast(),
            4,
        ))?;
        checked(WinHttpSendRequest(
            request.0,
            headers.as_ptr(),
            (headers.len() - 1) as u32,
            null(),
            0,
            0,
            0,
        ))?;
        checked(WinHttpReceiveResponse(request.0, null_mut()))?;
        let mut status = 0u32;
        let mut size = 4u32;
        checked(WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&raw mut status).cast(),
            &mut size,
            null_mut(),
        ))?;
        if status != 200 {
            bail!("Release service returned HTTP {status}");
        }
        let mut response = Vec::new();
        let mut buffer = [0u8; 8192];
        loop {
            ensure!(Instant::now() < deadline, "Release request timed out");
            let mut count = 0u32;
            checked(WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut count,
            ))?;
            if count == 0 {
                break;
            }
            let count = count as usize;
            ensure!(
                count <= buffer.len() && response.len() + count <= MAX_RESPONSE,
                "Release response too large"
            );
            response.extend_from_slice(&buffer[..count]);
        }
        stable_version(&response)
    }
}

fn stable_version(response: &[u8]) -> Result<Version> {
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
        draft: bool,
        prerelease: bool,
    }
    let release: Release = serde_json::from_slice(response)?;
    ensure!(!release.draft && !release.prerelease, "Release is not published and stable");
    let tag = release.tag_name.strip_prefix('v').context("Missing version tag prefix")?;
    let version = Version::parse(tag)?;
    ensure!(version.pre.is_empty() && version.build.is_empty(), "Unexpected stable tag");
    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_only_published_stable_version_tags_and_uses_semver_order() {
        let stable =
            stable_version(br#"{"tag_name":"v1.10.0","draft":false,"prerelease":false}"#).unwrap();
        assert!(stable > Version::parse("1.9.9").unwrap());
        assert!(stable > Version::parse("1.10.0-dev.1").unwrap());
        assert!(stable < Version::parse("1.11.0-dev.1").unwrap());
        for invalid in [
            br#"{"tag_name":"v1.10.0","draft":true,"prerelease":false}"#.as_slice(),
            br#"{"tag_name":"v1.10.0","draft":false,"prerelease":true}"#,
            br#"{"tag_name":"v1.10.0-beta","draft":false,"prerelease":false}"#,
            br#"{"tag_name":"../../unexpected","draft":false,"prerelease":false}"#,
            br#"{"tag_name":"v1.10.0"}"#,
        ] {
            assert!(stable_version(invalid).is_err());
        }
    }
}
