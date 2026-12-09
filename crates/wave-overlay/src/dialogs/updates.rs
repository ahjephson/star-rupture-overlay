//! Checks of the project's public stable release metadata.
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

pub(crate) struct UpdateCheck {
    receiver: Receiver<Result<Version>>,
    deadline: Instant,
}

#[derive(Default)]
pub(super) struct Updates {
    pending: RefCell<Option<UpdateCheck>>,
    available: RefCell<Option<Version>>,
}

impl Updates {
    pub(super) fn start(&self, state: &State) {
        let window = state.window.get();
        if self.pending.borrow().is_some() {
            return;
        }
        // SAFETY: The scalar timer is scoped to the Settings HWND and is destroyed with it.
        if unsafe { SetTimer(window, TIMER, 100, None) } == 0 {
            text(window, STATUS, OFFLINE);
            return;
        }
        match UpdateCheck::start() {
            Ok(Some(check)) => *self.pending.borrow_mut() = Some(check),
            outcome => {
                // SAFETY: The owned Settings timer is no longer needed for this click.
                unsafe { KillTimer(window, TIMER) };
                if let Err(error) = outcome {
                    eprintln!("Could not start update check: {error}");
                    text(window, STATUS, OFFLINE);
                } else {
                    text(window, STATUS, "An update check is already in progress.");
                }
                return;
            }
        }
        self.available.borrow_mut().take();
        self.refresh_visibility(state);
        text(window, STATUS, "Checking for updates…");
        // SAFETY: The owned button stays disabled until the UI receives the result.
        unsafe { EnableWindow(GetDlgItem(window, CHECK), 0) };
    }

    pub(super) fn poll(&self, state: &State) {
        let result = self.pending.borrow().as_ref().and_then(UpdateCheck::poll);
        let Some(result) = result else {
            return;
        };
        self.pending.borrow_mut().take();
        let window = state.window.get();
        // SAFETY: The dialog owns the timer and button. This runs on its message thread.
        unsafe {
            KillTimer(window, TIMER);
            EnableWindow(GetDlgItem(window, CHECK), 1);
        }
        let result = result.and_then(|latest| Ok((compare_installed(&latest)?, latest)));
        match result {
            Ok((Ordering::Less, latest)) => {
                text(window, STATUS, &format!("Version {latest} is available."));
                *self.available.borrow_mut() = Some(latest);
            }
            Ok((Ordering::Equal, _)) => text(window, STATUS, "You’re up to date."),
            Ok((Ordering::Greater, latest)) => text(
                window,
                STATUS,
                &format!("This build is newer than the latest stable release ({latest})."),
            ),
            Err(error) => {
                eprintln!("Could not check for updates: {error:#}");
                text(window, STATUS, OFFLINE);
            }
        }
        self.refresh_visibility(state);
    }

    pub(super) fn refresh_visibility(&self, state: &State) {
        let window = state.window.get();
        let visible = state.settings_page.get() == PAGE && self.available.borrow().is_some();
        // SAFETY: The release-notes button belongs to this dialog and only its visibility changes.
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

    pub(super) fn open_release(&self, window: HWND) {
        if let Some(version) = self.available.borrow().as_ref()
            && let Err(error) = open_release(window, version)
        {
            eprintln!("Could not open release notes: {error}");
            text(window, STATUS, "Couldn’t open the release notes in your browser.");
        }
    }
}

impl UpdateCheck {
    pub(crate) fn start() -> std::io::Result<Option<Self>> {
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
            return Err(error);
        }
        Ok(Some(Self {
            receiver,
            deadline: Instant::now() + CHECK_LIMIT,
        }))
    }

    pub(crate) fn poll(&self) -> Option<Result<Version>> {
        match self.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) if Instant::now() < self.deadline => None,
            Err(_) => Some(Err(anyhow::anyhow!("Update check did not finish in time"))),
        }
    }
}

pub(crate) fn compare_installed(latest: &Version) -> Result<Ordering> {
    Ok(Version::parse(env!("OVERLAY_APP_VERSION"))?.cmp_precedence(latest))
}

pub(crate) fn open_release(window: HWND, version: &Version) -> Result<()> {
    desktop::open(window, &format!("{}/releases/tag/v{version}", env!("CARGO_PKG_REPOSITORY")))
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
