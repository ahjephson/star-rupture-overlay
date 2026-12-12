//! Drive the actual Settings dialog without contacting Microsoft Store.
use super::{store::fake::*, *};
use crate::dialogs::{Context, Dialogs, SETTINGS, select_settings_page};
use std::path::PathBuf;
use windows::Services::Store::StorePackageUpdateState;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;

fn settings() -> (Dialogs, HWND) {
    let mut dialogs = Dialogs::default();
    dialogs.open(SETTINGS, null_mut(), Context::diagnostic(PathBuf::new())).unwrap();
    let state = &mut dialogs.windows[0].0;
    let window = state.window.get();
    // Open offscreen in diagnostic mode, then let the real WM_COMMAND handlers run.
    // The thread-local fake is already active before either update button can run.
    state.context.diagnostic = false;
    select_settings_page(window, PAGE);
    (dialogs, window)
}

fn click(window: HWND, control: i32) {
    // SAFETY: These scalar control messages target only the diagnostic's owned dialog.
    unsafe { SendMessageW(window, WM_COMMAND, control as usize, 0) };
}

fn tick(window: HWND) {
    // SAFETY: This scalar timer message targets only the diagnostic's owned dialog.
    unsafe { SendMessageW(window, WM_TIMER, TIMER, 0) };
}

fn assert_controls(window: HWND, status: &str, enabled: bool, action: Option<&str>) {
    let label = |id: i32| {
        let mut buffer = [0u16; 256];
        // SAFETY: The dialog is owned by the test and the buffer has the declared capacity.
        let len = unsafe { GetDlgItemTextW(window, id, buffer.as_mut_ptr(), buffer.len() as i32) };
        String::from_utf16_lossy(&buffer[..len as usize])
    };
    assert_eq!(label(STATUS), status);
    // SAFETY: These scalar queries inspect the diagnostic's owned child controls. The
    // dialog itself is hidden, so the action's style is checked instead of IsWindowVisible.
    let (check_enabled, action_visible) = unsafe {
        (
            IsWindowEnabled(GetDlgItem(window, CHECK)) != 0,
            GetWindowLongW(GetDlgItem(window, RELEASE), GWL_STYLE) as u32 & WS_VISIBLE != 0,
        )
    };
    assert_eq!(check_enabled, enabled);
    assert_eq!(action_visible, action.is_some());
    if let Some(action) = action {
        assert_eq!(label(RELEASE), action);
    }
}

fn check_handles_no_update_cancellation_and_errors() {
    for (response, expected, action) in [
        (CheckResponse::Current, "You’re up to date.", None),
        (CheckResponse::Cancelled, "The update check was cancelled. Check again to retry.", None),
        (
            CheckResponse::Error,
            "Couldn’t check Microsoft Store for updates.",
            Some("Open Microsoft Store"),
        ),
        (
            CheckResponse::StartError,
            "Couldn’t check Microsoft Store for updates.",
            Some("Open Microsoft Store"),
        ),
    ] {
        let fake = Guard::new(response);
        let (_dialogs, window) = settings();
        assert_controls(window, "Updates are provided by Microsoft Store.", true, None);

        click(window, CHECK);
        if !matches!(response, CheckResponse::StartError) {
            tick(window);
            assert_controls(window, "Checking for updates…", false, None);
            fake.0.ready.set(true);
            tick(window);
        }
        assert_controls(window, expected, true, action);
        assert_eq!(fake.0.checks.get(), 1);
        assert_eq!(fake.0.installs.get(), 0);
        if action.is_some() {
            click(window, RELEASE);
            assert_eq!(fake.0.listings.get(), 1);
        }

        fake.0.response.set(CheckResponse::Current);
        click(window, CHECK);
        fake.0.ready.set(true);
        tick(window);
        assert_controls(window, "You’re up to date.", true, None);
        assert_eq!(fake.0.checks.get(), 2);
    }
}

fn install_button_handles_success_cancellation_and_errors() {
    let failure = "Couldn’t install the update here. Try Microsoft Store.";
    let fallback = Some("Open Microsoft Store");
    for (response, expected, action) in [
        (
            InstallResponse::State(StorePackageUpdateState::Completed),
            "Microsoft Store installed the update.",
            None,
        ),
        (
            InstallResponse::State(StorePackageUpdateState::Canceled),
            "The update was cancelled. Check again to retry.",
            None,
        ),
        (InstallResponse::State(StorePackageUpdateState::OtherError), failure, fallback),
        (InstallResponse::Error, failure, fallback),
        (InstallResponse::StartError, failure, fallback),
    ] {
        let fake = Guard::new(CheckResponse::Available(response));
        let (_dialogs, window) = settings();
        click(window, CHECK);
        fake.0.ready.set(true);
        tick(window);
        assert_controls(
            window,
            "A Microsoft Store update is available.",
            true,
            Some("Install update"),
        );
        assert_eq!(fake.0.installs.get(), 0);

        click(window, RELEASE);
        if !matches!(response, InstallResponse::StartError) {
            tick(window);
            assert_controls(
                window,
                "Microsoft Store is downloading and installing the update…",
                false,
                None,
            );
            click(window, CHECK);
            click(window, RELEASE);
            fake.0.ready.set(true);
            tick(window);
        }
        assert_controls(window, expected, true, action);
        assert_eq!(fake.0.checks.get(), 1);
        assert_eq!(fake.0.installs.get(), 1);
        if action.is_some() {
            click(window, RELEASE);
            assert_eq!(fake.0.listings.get(), 1);
        }
        fake.0.response.set(CheckResponse::Current);
        click(window, CHECK);
        fake.0.ready.set(true);
        tick(window);
        assert_controls(window, "You’re up to date.", true, None);
    }
}

#[test]
fn store_dialog_handles_checks_and_installs() {
    const CHILD: &str = "STARRUPTURE_STORE_DIALOG_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        check_handles_no_update_cancellation_and_errors();
        install_button_handles_success_cancellation_and_errors();
        return;
    }

    // The renderer tests count GDI handles process-wide. Keep the real dialog and its
    // controls out of that process so the parallel test suite can check both reliably.
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "dialogs::updates::store_tests::store_dialog_handles_checks_and_installs",
        ])
        .env(CHILD, "1")
        .output()
        .expect("launch isolated Store dialog tests");
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "isolated Store dialog test failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
