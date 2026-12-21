//! Native checks and captures using owned windows and isolated preferences.
use super::*;
use anyhow::Context as _;
use std::{fs, path::Path};

/// Exercise owned dialogs and isolated preference files without shell actions or game access.
pub fn self_test(directory: &Path, paks: Option<&Path>) -> Result<()> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
    fs::create_dir_all(directory)?;
    // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
    // identity themselves, and neither dereference Rust memory nor transfer ownership.
    let foreground = unsafe { GetForegroundWindow() };
    let context = Context::diagnostic(directory.join("preferences.json"));
    check_startup_warning(directory, context.clone())?;
    let mut dialogs = Dialogs::default();
    dialogs.open(SETTINGS, std::ptr::null_mut(), context.clone())?;
    let window = dialogs.windows[0].0.window.get();
    dialogs.open(SETTINGS, std::ptr::null_mut(), context.clone())?;
    ensure!(dialogs.windows.len() == 1, "Settings opened more than one window");
    ensure!(
        // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only
        // scalar enabled/theme/invalidation state is changed or queried, with no Rust pointer
        // retained.
        unsafe { IsWindowEnabled(GetDlgItem(window, IDOK)) } == 0,
        "Save should start disabled"
    );
    ensure!(
        // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
        // initialized text/message buffers remain live until the call returns, with no retained
        // Rust pointers.
        unsafe { SendDlgItemMessageW(window, 111, CB_GETCURSEL, 0, 0) } == 0,
        "Default exit preference changed"
    );
    for (state, expected_label, expected_action) in [
        (desktop::ShortcutState::OtherCopy, "Shortcut points to another copy", "Update shortcut"),
        (desktop::ShortcutState::Current, "Desktop shortcut created", "Remove shortcut"),
        (desktop::ShortcutState::Other, "A different shortcut uses this name", "Create shortcut"),
        (desktop::ShortcutState::Missing, "No shortcut created", "Create shortcut"),
    ] {
        dialogs.windows[0].0.shortcut.set(state);
        shortcut_labels(&dialogs.windows[0].0);
        for (control, expected) in [(112, expected_label), (113, expected_action)] {
            let mut buffer = [0u16; 128];
            // SAFETY: These synchronous messages target owned UI controls/windows; scalar
            // parameters or initialized text/message buffers remain live until the call returns,
            // with no retained Rust pointers.
            let length = unsafe {
                GetDlgItemTextW(window, control, buffer.as_mut_ptr(), buffer.len() as i32)
            };
            ensure!(
                String::from_utf16_lossy(&buffer[..length as usize]) == expected,
                "Shortcut state label/action mismatch"
            );
        }
        if state == desktop::ShortcutState::OtherCopy {
            capture(window, &directory.join("settings-shortcut-update.bmp"))?;
            let dialog = &dialogs.windows[0].0;
            settings_message(
                dialog,
                "Shortcut updated. This action takes effect immediately.",
                MessageKind::Confirmation,
            );
            capture(window, &directory.join("settings-shortcut-feedback.bmp"))?;
            settings_message(dialog, "", MessageKind::Confirmation);
        }
    }
    ensure!(selected(&dialogs.windows[0].0).compass_enabled, "Compass should default on");
    // SAFETY: The diagnostic owns the dialog and checkbox and sends only scalar control messages.
    unsafe {
        SendDlgItemMessageW(window, 174, BM_SETCHECK, BST_UNCHECKED as usize, 0);
        SendMessageW(window, WM_COMMAND, 174, 0);
    }
    ensure!(
        !selected(&dialogs.windows[0].0).compass_enabled,
        "Compass checkbox did not update selection"
    );
    // SAFETY: IsWindowEnabled queries only the diagnostic's owned Save control.
    ensure!(
        // SAFETY: This query uses only the diagnostic-owned Save control.
        unsafe { IsWindowEnabled(GetDlgItem(window, IDOK)) } != 0,
        "Compass edit did not enable Save"
    );
    // SAFETY: Restore the owned checkbox using synchronous scalar messages.
    unsafe {
        SendDlgItemMessageW(window, 174, BM_SETCHECK, BST_CHECKED as usize, 0);
        SendMessageW(window, WM_COMMAND, 174, 0);
    }
    let state = &dialogs.windows[0].0;
    if let Some(paks) = paks {
        state.cave_preview.load_capture_asset(paks)?;
    }
    ensure!(
        selected(state).minimap.view == preferences::MinimapView::NorthUp,
        "Minimap should default to North up"
    );
    // SAFETY: Model the owned Minimap dropdown's scalar selection and change notification.
    unsafe {
        SendDlgItemMessageW(window, 204, CB_SETCURSEL, 1, 0);
        SendMessageW(window, WM_COMMAND, 204 | ((CBN_SELCHANGE as usize) << 16), 0);
    }
    // SAFETY: The query targets the diagnostic-owned Save button.
    let can_save = unsafe { IsWindowEnabled(GetDlgItem(window, IDOK)) } != 0;
    ensure!(
        selected(state).minimap.view == preferences::MinimapView::HeadingUp && can_save,
        "Heading up did not enable Save"
    );
    // SAFETY: Restore the owned dropdown before exercising the remaining preferences.
    unsafe { SendDlgItemMessageW(window, 204, CB_SETCURSEL, 0, 0) };
    ensure!(
        captured_codex_shortcut(state) == preferences::CodexShortcut::default(),
        "Codex should default to plain K"
    );
    write_shortcut(window, 189, u16::from(b'J'), 2);
    // SAFETY: This models the owned hotkey control's scalar change notification.
    unsafe { SendMessageW(window, WM_COMMAND, 189 | ((EN_CHANGE as usize) << 16), 0) };
    ensure!(
        // SAFETY: This queries the enabled state of the diagnostic dialog's Save button.
        unsafe { IsWindowEnabled(GetDlgItem(window, IDOK)) } != 0,
        "Changing the Codex shortcut did not enable Save"
    );
    ensure!(
        selected(state).codex_shortcut
            == preferences::CodexShortcut {
                key: u16::from(b'J'),
                modifiers: 2
            },
        "Codex shortcut did not capture the changed binding"
    );
    let recipe = preferences::RecipeSettings::default();
    write_shortcut(window, 189, recipe.key, recipe.modifiers);
    ensure!(save_settings(state).is_err(), "Conflicting shortcuts were accepted");
    let defaults = preferences::CodexShortcut::default();
    write_shortcut(window, 189, defaults.key, defaults.modifiers);
    check_settings_pages(&dialogs, state, directory)?;
    capture(window, &directory.join("settings.bmp"))?;
    let mut general = RECT::default();
    // SAFETY: Win32 validates the borrowed handle where required; every output points to an
    // initialized local struct or bounded writable slice that stays live for the synchronous query.
    unsafe {
        GetClientRect(window, &mut general);
    }
    select_settings_page(window, 3);
    capture(window, &directory.join("settings-recipe.bmp"))?;
    let before = selected(&dialogs.windows[0].0).recipe_tracker;
    // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
    // initialized text/message buffers remain live until the call returns, with no retained Rust
    // pointers.
    unsafe {
        SendDlgItemMessageW(window, 150, BM_SETCHECK, BST_UNCHECKED as usize, 0);
        SendMessageW(window, WM_COMMAND, 150, 0);
    }
    for id in RECIPE_FIELDS {
        ensure!(
            // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only
            // scalar enabled/theme/invalidation state is changed or queried, with no Rust pointer
            // retained.
            unsafe { IsWindowEnabled(GetDlgItem(window, id)) } == 0,
            "Disabled recipe control remained active: {id}"
        );
    }
    ensure!(
        // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only
        // scalar enabled/theme/invalidation state is changed or queried, with no Rust pointer
        // retained.
        unsafe { IsWindowEnabled(GetDlgItem(window, 150)) } != 0,
        "Recipe enable switch disabled itself"
    );
    ensure!(
        // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only
        // scalar enabled/theme/invalidation state is changed or queried, with no Rust pointer
        // retained.
        // SAFETY: This query uses only the diagnostic-owned Save control.
        unsafe { IsWindowEnabled(GetDlgItem(window, IDOK)) } != 0,
        "Disabling recipes did not enable Save"
    );
    let mut expected = before;
    expected.enabled = false;
    ensure!(
        selected(&dialogs.windows[0].0).recipe_tracker == expected,
        "Disabling recipes changed saved options"
    );
    capture(window, &directory.join("settings-recipe-disabled.bmp"))?;
    // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
    // initialized text/message buffers remain live until the call returns, with no retained Rust
    // pointers.
    unsafe {
        SendDlgItemMessageW(window, 150, BM_SETCHECK, BST_CHECKED as usize, 0);
        SendMessageW(window, WM_COMMAND, 150, 0);
    }
    for id in RECIPE_FIELDS {
        ensure!(
            // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only
            // scalar enabled/theme/invalidation state is changed or queried, with no Rust pointer
            // retained.
            unsafe { IsWindowEnabled(GetDlgItem(window, id)) } != 0,
            "Re-enabled recipe control stayed disabled: {id}"
        );
    }
    ensure!(
        selected(&dialogs.windows[0].0).recipe_tracker == before,
        "Re-enabling recipes lost options"
    );
    ensure!(
        // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only
        // scalar enabled/theme/invalidation state is changed or queried, with no Rust pointer
        // retained.
        unsafe { IsWindowEnabled(GetDlgItem(window, IDOK)) } == 0,
        "Restoring enable state left Save dirty"
    );
    error(&dialogs.windows[0].0, "Choose a shortcut including Alt or Ctrl.");
    let mut message_size = RECT::default();
    // SAFETY: Win32 validates the borrowed handle where required; every output points to an
    // initialized local struct or bounded writable slice that stays live for the synchronous query.
    unsafe {
        GetClientRect(window, &mut message_size);
    }
    capture(window, &directory.join("settings-recipe-message.bmp"))?;
    settings_message(&dialogs.windows[0].0, "", MessageKind::Confirmation);
    let mut restored_size = RECT::default();
    // SAFETY: Win32 validates the borrowed handle where required; every output points to an
    // initialized local struct or bounded writable slice that stays live for the synchronous query.
    unsafe {
        GetClientRect(window, &mut restored_size);
    }
    ensure!(
        [message_size.right, message_size.bottom] == [restored_size.right, restored_size.bottom],
        "Showing or dismissing a Settings message changed the dialog size"
    );
    let mut compact = RECT::default();
    // SAFETY: Win32 validates the borrowed handle where required; every output points to an
    // initialized local struct or bounded writable slice that stays live for the synchronous query.
    unsafe {
        GetClientRect(window, &mut compact);
    }
    ensure!(compact.right == general.right, "Tab changes altered the settings width");
    *context.recipe_status.borrow_mut() =
        "Preparing recipe icons. You can keep playing while setup finishes.".into();
    dialogs.refresh_recipe_status();
    let mut with_status = RECT::default();
    // SAFETY: Win32 validates the borrowed handle where required; every output points to an
    // initialized local struct or bounded writable slice that stays live for the synchronous query.
    unsafe {
        GetClientRect(window, &mut with_status);
    }
    // SAFETY: The style query targets the owned recipe status control.
    let status_visible =
        unsafe { GetWindowLongPtrW(GetDlgItem(window, 154), GWL_STYLE) } as u32 & WS_VISIBLE != 0;
    ensure!(
        with_status.bottom == compact.bottom && status_visible,
        "Recipe setup status should appear without resizing Settings"
    );
    capture(window, &directory.join("settings-recipe-status.bmp"))?;
    context.recipe_status.borrow_mut().clear();
    dialogs.refresh_recipe_status();
    // SAFETY: Win32 validates the borrowed handle where required; every output points to an
    // initialized local struct or bounded writable slice that stays live for the synchronous query.
    unsafe {
        GetClientRect(window, &mut with_status);
    }
    ensure!(with_status.bottom == compact.bottom, "Empty setup status left blank space");
    ensure!(
        // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
        // identity themselves, and neither dereference Rust memory nor transfer ownership.
        unsafe { GetWindowLongPtrW(GetDlgItem(window, 150), GWL_STYLE) } as u32 & WS_VISIBLE != 0,
        "Recipe tab controls hidden"
    );
    ensure!(
        // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
        // identity themselves, and neither dereference Rust memory nor transfer ownership.
        unsafe { GetWindowLongPtrW(GetDlgItem(window, 110), GWL_STYLE) } as u32 & WS_VISIBLE == 0,
        "General tab overlaps recipe controls"
    );
    select_settings_page(window, 0);
    ensure!(
        shortcut_text(&dialogs.windows[0].0) == "Alt+X",
        "Default recipe shortcut is not Alt+X"
    );
    ensure!(
        // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
        // initialized text/message buffers remain live until the call returns, with no retained
        // Rust pointers.
        unsafe { SendDlgItemMessageW(window, 150, BM_GETCHECK, 0, 0) } == BST_CHECKED as isize,
        "Recipe tracker default changed"
    );
    ensure!(
        // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
        // initialized text/message buffers remain live until the call returns, with no retained
        // Rust pointers.
        unsafe { SendDlgItemMessageW(window, 157, BM_GETCHECK, 0, 0) } == BST_CHECKED as isize,
        "Double-click pinning default changed"
    );
    ensure!(!checked(window, REMEMBER_GUEST_PINS), "Guest pin persistence default changed");
    // Exercise the native control using only this diagnostic thread's keyboard state
    // and messages to our owned child HWND; no desktop input is injected.
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
        struct Keyboard([u8; 256]);
        impl Drop for Keyboard {
            fn drop(&mut self) {
                // SAFETY: The keyboard-state array has exactly 256 initialized bytes; these calls
                // affect only this diagnostic thread, and the guard restores the saved state before
                // leaving the fixture.
                unsafe {
                    SetKeyboardState(self.0.as_ptr());
                }
            }
        }
        let mut saved = Keyboard([0; 256]);
        ensure!(
            // SAFETY: The keyboard-state array has exactly 256 initialized bytes; these calls
            // affect only this diagnostic thread, and the guard restores the saved state before
            // leaving the fixture.
            unsafe { GetKeyboardState(saved.0.as_mut_ptr()) } != 0,
            "Keyboard state unavailable"
        );
        for (key, modifiers) in [(0x4a, 3), (0x78, 6), (0x31, 1)] {
            let mut keys = [0u8; 256];
            for (flag, virtual_key) in [(1, VK_MENU), (2, VK_CONTROL), (4, VK_SHIFT)] {
                if modifiers & flag != 0 {
                    keys[virtual_key as usize] = 0x80;
                }
            }
            // SAFETY: The keyboard-state array has exactly 256 initialized bytes; these calls
            // affect only this diagnostic thread, and the guard restores the saved state before
            // leaving the fixture.
            ensure!(unsafe { SetKeyboardState(keys.as_ptr()) } != 0, "Diagnostic keyboard state");
            // SAFETY: These synchronous messages target owned UI controls/windows; scalar
            // parameters or initialized text/message buffers remain live until the call returns,
            // with no retained Rust pointers.
            unsafe {
                SendDlgItemMessageW(window, 151, HKM_SETHOTKEY, 0, 0);
                SendDlgItemMessageW(window, 151, WM_KEYDOWN, key as usize, 1);
                SendDlgItemMessageW(window, 151, WM_KEYUP, key as usize, 1);
            }
            ensure!(
                preferences::parse_shortcut(&shortcut_text(&dialogs.windows[0].0))?
                    == (key, modifiers),
                "Native keypress capture lost a modifier or key"
            );
        }
        drop(saved);
        set_shortcut(
            window,
            preferences::RecipeSettings {
                key: 0x7b,
                modifiers: 2,
                ..Default::default()
            },
        );
        ensure!(save_settings(&dialogs.windows[0].0).is_err(), "Reserved F12 shortcut was saved");
        set_shortcut(
            window,
            preferences::RecipeSettings {
                key: 0x41,
                modifiers: 0,
                ..Default::default()
            },
        );
        ensure!(
            save_settings(&dialogs.windows[0].0).is_err(),
            "Shortcut without Alt/Ctrl was saved"
        );
        for key in [0x61, 0x6b] {
            set_shortcut(
                window,
                preferences::RecipeSettings {
                    key,
                    modifiers: 2,
                    ..Default::default()
                },
            );
            ensure!(
                captured_shortcut(&dialogs.windows[0].0).key == key,
                "Captured virtual key was remapped"
            );
            ensure!(
                save_settings(&dialogs.windows[0].0).is_err(),
                "Unsupported numpad key was saved as a letter"
            );
            ensure!(
                selected(&dialogs.windows[0].0).recipe_tracker.key == 0x58,
                "Invalid capture replaced the previous key"
            );
        }
        ensure!(
            context.preferences.get() == Preferences::default(),
            "Invalid capture changed preferences"
        );
        // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
        // initialized text/message buffers remain live until the call returns, with no retained
        // Rust pointers.
        unsafe {
            SendDlgItemMessageW(window, 150, BM_SETCHECK, BST_UNCHECKED as usize, 0);
            SendMessageW(window, WM_COMMAND, 150, 0);
        }
        save_settings(&dialogs.windows[0].0)?;
        let disabled = preferences::load(&context.preferences_path)?.recipe_tracker;
        ensure!(
            !disabled.enabled && disabled.key == 0x58 && disabled.modifiers == 1,
            "Disabling with an invalid capture did not preserve the valid shortcut"
        );
        context.preferences.set(Preferences::default());
        // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
        // initialized text/message buffers remain live until the call returns, with no retained
        // Rust pointers.
        unsafe {
            SendDlgItemMessageW(window, 150, BM_SETCHECK, BST_CHECKED as usize, 0);
            SendMessageW(window, WM_COMMAND, 150, 0);
        }
        set_shortcut(window, preferences::RecipeSettings::default());
        dirty(&dialogs.windows[0].0);
        ensure!(
            // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only
            // scalar enabled/theme/invalidation state is changed or queried, with no Rust pointer
            // retained.
            unsafe { IsWindowEnabled(GetDlgItem(window, IDOK)) } == 0,
            "Restoring the shortcut did not clear dirty state"
        );
    }
    ensure!(checked(window, 191), "Startup notifications should default to enabled");
    let mut selected_label = [0u16; 128];
    // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
    // initialized text/message buffers remain live until the call returns, with no retained Rust
    // pointers.
    let selected_length = unsafe {
        GetDlgItemTextW(window, 111, selected_label.as_mut_ptr(), selected_label.len() as i32)
    };
    ensure!(
        String::from_utf16_lossy(&selected_label[..selected_length as usize])
            == "Keep running in the tray",
        "Selected exit preference is not visible to Windows controls"
    );
    ensure!(
        // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
        // initialized text/message buffers remain live until the call returns, with no retained
        // Rust pointers.
        unsafe { SendDlgItemMessageW(window, 156, CB_GETCURSEL, 0, 0) } == 0,
        "Default countdown format should show hours when needed"
    );
    // Diagnostic windows remain hidden when reused too.
    // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
    // initialized text/message buffers remain live until the call returns, with no retained Rust
    // pointers.
    unsafe {
        SendDlgItemMessageW(window, 111, CB_SETCURSEL, 1, 0);
        SendDlgItemMessageW(window, 156, CB_SETCURSEL, 1, 0);
        SendDlgItemMessageW(window, 150, BM_SETCHECK, BST_UNCHECKED as usize, 0);
        SendMessageW(window, WM_COMMAND, 111 | ((CBN_SELCHANGE as usize) << 16), 0);
    }
    ensure!(
        // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only
        // scalar enabled/theme/invalidation state is changed or queried, with no Rust pointer
        // retained.
        // SAFETY: This query uses only the diagnostic-owned Save control.
        unsafe { IsWindowEnabled(GetDlgItem(window, IDOK)) } != 0,
        "Edited settings did not enable Save"
    );
    // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
    // initialized text/message buffers remain live until the call returns, with no retained Rust
    // pointers.
    unsafe {
        SendMessageW(window, WM_COMMAND, IDCANCEL as usize, 0);
    }
    ensure!(context.preferences.get() == Preferences::default(), "Cancel changed preferences");
    // Existing installs may have a position saved by the old dropdown.
    let mut prior = context.preferences.get();
    prior.recipe_tracker.position = 2;
    context.preferences.set(prior);
    dialogs.open(SETTINGS, std::ptr::null_mut(), context.clone())?;
    let window = dialogs.windows[0].0.window.get();
    // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
    // initialized text/message buffers remain live until the call returns, with no retained Rust
    // pointers.
    unsafe {
        SendDlgItemMessageW(window, 191, BM_SETCHECK, BST_UNCHECKED as usize, 0);
        SendMessageW(window, WM_COMMAND, 191, 0);
        assert_ne!(IsWindowEnabled(GetDlgItem(window, IDOK)), 0);
        SendDlgItemMessageW(window, updates::ON_STARTUP, BM_SETCHECK, BST_UNCHECKED as usize, 0);
        SendDlgItemMessageW(window, updates::DAILY, BM_SETCHECK, BST_CHECKED as usize, 0);
        SendDlgItemMessageW(window, 111, CB_SETCURSEL, 2, 0);
        SendDlgItemMessageW(window, 156, CB_SETCURSEL, 1, 0);
        set_shortcut(
            window,
            preferences::RecipeSettings {
                key: 0x4a,
                modifiers: 3,
                ..Default::default()
            },
        );
        SendDlgItemMessageW(window, 157, BM_SETCHECK, BST_UNCHECKED as usize, 0);
        SendDlgItemMessageW(window, REMEMBER_GUEST_PINS, BM_SETCHECK, BST_CHECKED as usize, 0);
        SendDlgItemMessageW(window, 153, CB_SETCURSEL, 2, 0);
        text(window, 183, "50");
        text(window, 185, "65");
        SendMessageW(window, WM_COMMAND, IDOK as usize, 0);
    }
    ensure!(
        preferences::load(&context.preferences_path)?.compass.arrival_metres == 50
            && context.preferences.get().compass.departure_metres == 65,
        "Arrival distances did not persist through native controls"
    );
    ensure!(
        !preferences::load(&context.preferences_path)?.startup_notification,
        "Startup notification preference was not saved"
    );
    ensure!(
        !preferences::load(&context.preferences_path)?.check_updates_on_startup,
        "Startup update checks preference was not saved"
    );
    ensure!(
        preferences::load(&context.preferences_path)?.check_updates_daily,
        "Daily update checks preference was not saved"
    );
    ensure!(
        preferences::load(&context.preferences_path)?.game_exit == GameExit::Exit,
        "Save did not persist exit preference"
    );
    ensure!(
        context.preferences.get().game_exit == GameExit::Exit,
        "Save did not update running preferences"
    );
    ensure!(
        preferences::load(&context.preferences_path)?.countdown_format
            == starrupture_observation_model::wave::CountdownFormat::Minutes,
        "Save did not persist countdown format"
    );
    ensure!(
        context.preferences.get().countdown_format
            == starrupture_observation_model::wave::CountdownFormat::Minutes,
        "Save did not update countdown format"
    );
    let recipe = preferences::load(&context.preferences_path)?.recipe_tracker;
    ensure!(
        recipe.key == 0x4a
            && recipe.modifiers == 3
            && recipe.position == 2
            && recipe.scale == 125
            && !recipe.double_click_pin
            && recipe.remember_guest_pins,
        "Recipe preferences did not round trip through native controls"
    );
    let mut disabled = context.preferences.get();
    disabled.recipe_tracker.enabled = false;
    context.preferences.set(disabled);
    dialogs.open(SETTINGS, std::ptr::null_mut(), context.clone())?;
    let disabled_window = dialogs.windows[0].0.window.get();
    for id in RECIPE_FIELDS {
        ensure!(
            // SAFETY: The UI/fixture owns the dialog and its resource-template child handles; only
            // scalar enabled/theme/invalidation state is changed or queried, with no Rust pointer
            // retained.
            unsafe { IsWindowEnabled(GetDlgItem(disabled_window, id)) } == 0,
            "Initially disabled tracker field is active: {id}"
        );
    }
    // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
    // initialized text/message buffers remain live until the call returns, with no retained Rust
    // pointers.
    unsafe {
        SendMessageW(disabled_window, WM_COMMAND, IDCANCEL as usize, 0);
    }
    ensure!(!context.preferences.get().recipe_tracker.enabled, "Cancel enabled the tracker");
    let blocked = directory.join("blocked-preferences.json");
    let original = fs::read(&context.preferences_path)?;
    fs::write(&blocked, &original)?;
    let original_permissions = fs::metadata(&blocked)?.permissions();
    let mut permissions = original_permissions.clone();
    permissions.set_readonly(true);
    fs::set_permissions(&blocked, permissions)?;
    let mut failure = context.clone();
    failure.preferences_path = blocked.clone();
    dialogs.open(SETTINGS, std::ptr::null_mut(), failure)?;
    let window = dialogs.windows[0].0.window.get();
    // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
    // initialized text/message buffers remain live until the call returns, with no retained Rust
    // pointers.
    unsafe {
        SendDlgItemMessageW(window, 111, CB_SETCURSEL, 1, 0);
        SendDlgItemMessageW(window, 156, CB_SETCURSEL, 1, 0);
        SendMessageW(window, WM_COMMAND, IDOK as usize, 0);
    }
    // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
    // identity themselves, and neither dereference Rust memory nor transfer ownership.
    ensure!(unsafe { IsWindow(window) } != 0, "Save failure closed Settings");
    let support = support_details(&context.connection.borrow(), &context.preferences_diagnostics);
    ensure!(
        support
            .contains("Last settings save failure this session: The settings file is read-only."),
        "The read-only preflight failure did not reach support details"
    );
    ensure!(!support.contains("blocked"), "Support details included a settings path");
    dialogs.open_save_error(window)?;
    let error_dialog = dialogs
        .windows
        .iter()
        .find(|dialog| dialog.0.kind == PREFERENCES_WARNING)
        .context("Save error did not open a dialog")?;
    let error_window = error_dialog.0.window.get();
    let mut value = [0u16; 512];
    // SAFETY: The fixture owns Settings, its warning and the writable text buffer.
    let length = unsafe {
        ensure!(
            GetWindow(error_window, GW_OWNER) == window,
            "Settings does not own the save error"
        );
        ensure!(IsWindowEnabled(window) == 0, "Settings stayed interactive behind the save error");
        ensure!(
            IsWindowEnabled(GetDlgItem(error_window, PREFERENCES_WARNING_COPY)) != 0,
            "Copy error is unavailable"
        );
        GetDlgItemTextW(
            error_window,
            PREFERENCES_WARNING_DETAIL,
            value.as_mut_ptr(),
            value.len() as i32,
        )
    };
    let expected = "The settings file is read-only.";
    ensure!(
        String::from_utf16_lossy(&value[..length as usize]) == expected,
        "The save dialog did not explain the read-only file"
    );
    let copy =
        error_dialog.0.warning.borrow().as_ref().context("Missing save warning")?.copy_text();
    ensure!(copy.ends_with(expected), "Copy error lost the save failure text");
    capture(error_window, &directory.join("settings-preferences-error.bmp"))?;
    // SAFETY: These scalar commands exercise Back to Settings on the owned warning.
    unsafe {
        SendMessageW(error_window, WM_COMMAND, IDCANCEL as usize, 0);
        ensure!(IsWindow(error_window) == 0, "Back to Settings did not dismiss the save error");
        ensure!(IsWindowEnabled(window) != 0, "Settings remained disabled after the warning");
        ensure!(
            SendDlgItemMessageW(window, 111, CB_GETCURSEL, 0, 0) == 1,
            "Save error discarded the selection"
        );
    }
    ensure!(fs::read(&blocked)? == original, "The blocked save changed the original file");
    ensure!(
        !blocked.with_extension(format!("{}.tmp", std::process::id())).exists(),
        "The blocked save created a temporary preferences file"
    );
    fs::set_permissions(&blocked, original_permissions)?;
    fs::remove_file(&blocked)?;
    ensure!(
        context.preferences.get().game_exit == GameExit::Exit,
        "Failed save changed preferences"
    );
    // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
    // initialized text/message buffers remain live until the call returns, with no retained Rust
    // pointers.
    unsafe {
        SendMessageW(window, WM_COMMAND, IDCANCEL as usize, 0);
    }
    context.connection.borrow_mut().update(crate::connection::GameStatus::Running {pid:123,creation_ticks:456,details: Default::default(),executable:r"D:\SteamLibrary\steamapps\common\StarRupture\StarRupture\Binaries\Win64\StarRuptureGameSteam-Win64-Shipping.exe".into(),supported:true});
    context.connection.borrow_mut().ready(123);
    check_settings_header(&mut dialogs, &context)?;
    dialogs.open(ABOUT, std::ptr::null_mut(), context.clone())?;
    let about =
        dialogs.windows.iter().find(|dialog| dialog.0.kind == ABOUT).unwrap().0.window.get();
    // SAFETY: The fixture owns this native dialog and validates the resource's button ID.
    let save = unsafe { GetDlgItem(about, 146) };
    ensure!(!save.is_null(), "The Save diagnostics button is missing");
    // SAFETY: The fixture owns this child control throughout both checks.
    unsafe {
        ensure!(IsWindowEnabled(save) == 0, "Diagnostics enabled before a gameplay report");
        context.diagnostics_ready.set(true);
        dialogs.refresh_about();
        ensure!(IsWindowEnabled(save) != 0, "Diagnostics still disabled with a gameplay report");
    }
    // SAFETY: The About window is owned, and the buffer remains valid for the synchronous read.
    let length = unsafe { GetDlgItemTextW(about, 120, value.as_mut_ptr(), value.len() as i32) };
    ensure!(length > 0, "About version text is missing");
    fs::write(directory.join("about-version.txt"), String::from_utf16(&value[..length as usize])?)?;
    ensure!(
        // SAFETY: The diagnostic owns the About window and queries only scalar style bits.
        unsafe { GetWindowLongW(about, GWL_STYLE) } as u32 & WS_CAPTION == 0,
        "About should use its own header without a system caption"
    );
    capture(about, &directory.join("about.bmp"))?;
    let mut icon_rect = RECT::default();
    // SAFETY: Win32 validates the borrowed handle where required; every output points to an
    // initialized local struct or bounded writable slice that stays live for the synchronous query.
    unsafe {
        GetWindowRect(GetDlgItem(about, 143), &mut icon_rect);
    }
    // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
    // identity themselves, and neither dereference Rust memory nor transfer ownership.
    let dpi = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(about) }.max(96);
    ensure!(
        icon_rect.right - icon_rect.left == (57 * dpi as i32 + 48) / 96,
        "About artwork is not sized for the dialog DPI"
    );
    crate::status::self_test(about, directory)?;
    context.connection.borrow_mut().update(crate::connection::GameStatus::Running {
        pid: 123,
        creation_ticks: 456,
        details: Default::default(),
        executable: r"D:\SteamLibrary\StarRuptureGameSteam-Win64-Shipping.exe".into(),
        supported: false,
    });
    dialogs.refresh_about();
    capture(about, &directory.join("about-unsupported.bmp"))?;
    context.connection.borrow_mut().update(crate::connection::GameStatus::Waiting);
    dialogs.refresh_about();
    capture(about, &directory.join("about-waiting.bmp"))?;
    // SAFETY: These synchronous messages target owned UI controls/windows; scalar parameters or
    // initialized text/message buffers remain live until the call returns, with no retained Rust
    // pointers.
    let length = unsafe { GetDlgItemTextW(about, 121, value.as_mut_ptr(), value.len() as i32) };
    ensure!(
        String::from_utf16_lossy(&value[..length as usize]) == "Waiting for StarRupture",
        "About did not follow connection changes"
    );
    let notice_open = std::time::Instant::now();
    dialogs.open_notices(about)?;
    eprintln!("Licence dialog initialized in {:?}", notice_open.elapsed());
    for id in [NOTICES_DEPENDENCIES, NOTICES_FONT] {
        eprintln!("{}", notice_url(id).context("Missing licence link")?);
    }
    let notices_window =
        dialogs.windows.iter().find(|dialog| dialog.0.kind == NOTICES).unwrap().0.window.get();
    // SAFETY: These handles belong to the fixture, and the Win32 queries use scalar arguments.
    unsafe {
        ensure!(
            GetWindow(notices_window, GW_OWNER) == about,
            "About does not own the licence dialog"
        );
        ensure!(IsWindowEnabled(about) == 0, "About still accepts input behind the licence dialog");
        ensure!(
            GetWindowLongW(notices_window, GWL_EXSTYLE) as u32 & WS_EX_APPWINDOW == 0,
            "Licence dialog has its own taskbar entry"
        );
    }
    dialogs.open_notices(about)?;
    ensure!(
        dialogs.windows.iter().filter(|dialog| dialog.0.kind == NOTICES).count() == 1,
        "Licence dialog opened twice"
    );
    let expected: Vec<_> = notices().encode_utf16().collect();
    let mut actual = vec![0; expected.len() + 1];
    // SAFETY: The dialog is owned by this fixture, and the writable buffer includes a terminator.
    let length = unsafe {
        GetDlgItemTextW(notices_window, NOTICES_TEXT, actual.as_mut_ptr(), actual.len() as i32)
    };
    ensure!(
        actual[..length as usize] == expected,
        "Licence dialog did not display the complete notices"
    );
    if dialogs.windows.iter().any(|dialog| {
        dialog.0.kind == NOTICES
            && dialog.0.settings_style.as_ref().is_some_and(|style| style.is_dark())
    }) {
        notices_scroll::verify(notices_window)?;
    }
    capture(notices_window, &directory.join("licence-notices.bmp"))?;
    // SAFETY: Pressing Close sends a scalar command to the live owned dialog.
    unsafe {
        SendMessageW(notices_window, WM_COMMAND, IDCANCEL as usize, 0);
        ensure!(IsWindow(notices_window) == 0, "Licence dialog did not close");
        ensure!(IsWindowEnabled(about) != 0, "Closing licence dialog left About disabled");
    }
    dialogs.open_notices(about)?;
    let notices_window =
        dialogs.windows.iter().find(|dialog| dialog.0.kind == NOTICES).unwrap().0.window.get();
    // SAFETY: This test owns both windows and exercises the native title-bar close path.
    unsafe {
        SendMessageW(notices_window, WM_CLOSE, 0, 0);
        ensure!(IsWindow(notices_window) == 0, "Licence dialog ignored the close message");
        ensure!(IsWindowEnabled(about) != 0, "Closing licence dialog left About disabled");
    }
    dialogs.prune();
    dialogs.open(EXIT_PROMPT, std::ptr::null_mut(), context)?;
    let prompt =
        dialogs.windows.iter().find(|dialog| dialog.0.kind == EXIT_PROMPT).unwrap().0.window.get();
    capture(prompt, &directory.join("exit-prompt.bmp"))?;
    let handles: Vec<_> = dialogs.windows.iter().map(|dialog| dialog.0.window.get()).collect();
    drop(dialogs);
    ensure!(
        // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
        // identity themselves, and neither dereference Rust memory nor transfer ownership.
        handles.iter().all(|window| unsafe { IsWindow(*window) } == 0),
        "Dialog resources survived close"
    );
    ensure!(
        // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
        // identity themselves, and neither dereference Rust memory nor transfer ownership.
        unsafe { GetForegroundWindow() } == foreground,
        "Hidden diagnostics changed foreground focus"
    );
    println!(
        "Native dialog checks passed: defaults, Cancel, Save, persistence failure, connection refresh and cleanup. Startup, shortcuts, clipboard and game launch unchanged."
    );
    Ok(())
}

fn check_settings_header(dialogs: &mut Dialogs, context: &Context) -> Result<()> {
    use windows_sys::Win32::{
        Graphics::Gdi::{ClientToScreen, CreateRectRgn, DeleteObject, GetWindowRgn, PtInRegion},
        UI::Input::KeyboardAndMouse::VK_F4,
    };
    dialogs.open(SETTINGS, std::ptr::null_mut(), context.clone())?;
    let window = dialogs.windows[0].0.window.get();
    // SAFETY: The hidden diagnostic owns the Settings children and all coordinate buffers.
    // The test region is owned locally and is released before evaluating the assertions.
    unsafe {
        ensure!(
            GetWindowLongW(window, GWL_STYLE) as u32 & WS_CAPTION == 0
                && SendDlgItemMessageW(window, SETTINGS_ICON, STM_GETICON, 0, 0) != 0,
            "Settings should have an app icon and no system caption"
        );
        let pack =
            |point: POINT| (u32::from(point.x as u16) | (u32::from(point.y as u16) << 16)) as isize;
        let mut header = POINT {
            x: 3,
            y: 3,
        };
        ClientToScreen(window, &mut header);
        ensure!(
            SendMessageW(window, WM_NCHITTEST, 0, pack(header)) == HTCAPTION as isize,
            "Settings header does not support dragging"
        );
        let mut close = RECT::default();
        GetWindowRect(GetDlgItem(window, SETTINGS_CLOSE), &mut close);
        let centre = POINT {
            x: (close.left + close.right) / 2,
            y: (close.top + close.bottom) / 2,
        };
        ensure!(
            SendMessageW(window, WM_NCHITTEST, 0, pack(centre)) != HTCAPTION as isize,
            "Settings Close button overlaps the draggable header"
        );
        let region = CreateRectRgn(0, 0, 0, 0);
        ensure!(!region.is_null(), "Could not allocate test region");
        let has_region = GetWindowRgn(window, region) != 0;
        let mut client = RECT::default();
        GetClientRect(window, &mut client);
        let corners_clipped = PtInRegion(region, client.right - 4, 2) == 0
            && PtInRegion(region, client.right - 4, client.bottom - 4) == 0
            && PtInRegion(region, 4, 4) != 0;
        DeleteObject(region);
        ensure!(
            !has_region || corners_clipped,
            "Settings region does not follow the clipped panel"
        );
        SendMessageW(window, WM_COMMAND, SETTINGS_CLOSE as usize, 0);
        ensure!(IsWindow(window) == 0, "Settings Close did not dismiss the dialog");
    }
    dialogs.open(SETTINGS, std::ptr::null_mut(), context.clone())?;
    let window = dialogs.windows[0].0.window.get();
    let close = MSG {
        hwnd: window,
        message: WM_SYSKEYDOWN,
        wParam: VK_F4 as usize,
        lParam: 1 << 29,
        ..Default::default()
    };
    ensure!(dialogs.translate(&close), "Settings did not handle Alt+F4");
    // SAFETY: Windows validates the diagnostic handle after the close message.
    ensure!(unsafe { IsWindow(window) } == 0, "Alt+F4 did not close Settings");
    Ok(())
}

fn check_startup_warning(directory: &Path, context: Context) -> Result<()> {
    struct Fixture {
        state: Box<State>,
        output: PathBuf,
        result: Option<Result<()>>,
    }

    /// # Safety
    /// WM_INITDIALOG passes the live fixture below. All other messages retain their Win32 parameters.
    unsafe extern "system" fn capture_warning(
        window: HWND,
        message: u32,
        w: usize,
        l: isize,
    ) -> isize {
        if message == WM_INITDIALOG {
            // SAFETY: The synchronous modal call keeps the fixture and its boxed State live.
            let fixture = unsafe { &mut *(l as *mut Fixture) };
            let state = std::ptr::from_mut(fixture.state.as_mut()) as isize;
            // SAFETY: The regular callback initializes this HWND with the fixture's stable State.
            unsafe { procedure(window, message, w, state) };
            fixture.result = Some((|| {
                use windows_sys::Win32::UI::HiDpi::{
                    AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                    GetWindowDpiAwarenessContext,
                };
                // SAFETY: Read the live startup dialog's DPI context without changing it.
                let native_dpi = unsafe {
                    AreDpiAwarenessContextsEqual(
                        GetWindowDpiAwarenessContext(window),
                        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                    )
                };
                ensure!(native_dpi != 0, "Startup preferences dialog used bitmap scaling");
                let mut value = [0u16; 128];
                // SAFETY: The modal dialog owns the detail control and the buffer is writable.
                let length = unsafe {
                    GetDlgItemTextW(
                        window,
                        PREFERENCES_WARNING_DETAIL,
                        value.as_mut_ptr(),
                        value.len() as i32,
                    )
                };
                let detail = String::from_utf16_lossy(&value[..length as usize]);
                ensure!(
                    detail.starts_with("Could not read preferences\r\n")
                        && detail.ends_with(" (Windows error 5)")
                        && !detail.contains("(os error 5)")
                        && !detail.contains("\r\n (Windows"),
                    "Startup warning lost the Windows message or code"
                );
                let copy = fixture
                    .state
                    .warning
                    .borrow()
                    .as_ref()
                    .context("Missing startup warning")?
                    .copy_text();
                ensure!(copy.ends_with(&detail), "Copy error lost the Windows message");
                capture(window, &fixture.output)
            })());
            // SAFETY: Exercise the normal Continue action on the live modal dialog.
            unsafe { SendMessageW(window, WM_COMMAND, IDCANCEL as usize, 0) };
            return 0;
        }
        // SAFETY: All other modal messages are forwarded to the regular callback unchanged.
        unsafe { procedure(window, message, w, l) }
    }

    let mut fixture = Fixture {
        state: State::new(PREFERENCES_WARNING, std::ptr::null_mut(), context),
        output: directory.join("preferences-startup-warning.bmp"),
        result: None,
    };
    let error = anyhow::Error::new(std::io::Error::from_raw_os_error(5))
        .context("Could not read preferences");
    let detail = preferences::Failure::from_error(&error).detail(&error);
    fixture.state.warning.replace(Some(PreferencesWarning::load(detail)));
    // SAFETY: The fixture remains on this thread until the dialog returns.
    let result = unsafe {
        DialogBoxParamW(
            GetModuleHandleW(std::ptr::null()),
            std::ptr::without_provenance(PREFERENCES_WARNING as usize),
            std::ptr::null_mut(),
            Some(capture_warning),
            std::ptr::from_mut(&mut fixture) as isize,
        )
    };
    ensure!(
        result == IDCANCEL as isize && fixture.state.window.get().is_null(),
        "Startup warning did not close cleanly"
    );
    fixture.result.context("Startup warning did not initialize")?
}

pub(crate) fn capture(window: HWND, path: &Path) -> Result<()> {
    capture_native(window, path, None)
}

fn capture_native(window: HWND, path: &Path, popup: Option<HWND>) -> Result<()> {
    use windows_sys::Win32::Graphics::Gdi::*;
    let mut rect = RECT::default();
    // SAFETY: Win32 validates the borrowed handle where required; every output points to an
    // initialized local struct or bounded writable slice that stays live for the synchronous query.
    ensure!(unsafe { GetWindowRect(window, &mut rect) } != 0, "Could not measure dialog");
    struct OffscreenWindow(HWND, RECT);
    impl Drop for OffscreenWindow {
        fn drop(&mut self) {
            // SAFETY: The UI thread uses owned overlay/menu HWNDs and borrowed comparison handles;
            // native position/style values are scalar, and referenced menu/state objects remain
            // alive through synchronous dispatch.
            unsafe {
                ShowWindow(self.0, SW_HIDE);
                SetWindowPos(
                    self.0,
                    std::ptr::null_mut(),
                    self.1.left,
                    self.1.top,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE,
                );
            }
        }
    }
    let _visible = OffscreenWindow(window, rect);
    // SAFETY: The UI thread uses owned overlay/menu HWNDs and borrowed comparison handles; native
    // position/style values are scalar, and referenced menu/state objects remain alive through
    // synchronous dispatch.
    unsafe {
        SetWindowPos(
            window,
            std::ptr::null_mut(),
            -30000,
            -30000,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE,
        );
        ShowWindow(window, SW_SHOWNOACTIVATE);
        RedrawWindow(
            window,
            std::ptr::null(),
            std::ptr::null_mut(),
            RDW_UPDATENOW | RDW_ALLCHILDREN | RDW_INVALIDATE,
        );
    }
    struct OpenCombo(HWND);
    impl Drop for OpenCombo {
        fn drop(&mut self) {
            // SAFETY: The combo belongs to the diagnostic dialog and takes a scalar close request.
            unsafe { SendMessageW(self.0, CB_SHOWDROPDOWN, 0, 0) };
        }
    }
    let _open = popup.map(OpenCombo);
    let window = if let Some(combo) = popup {
        let mut info = COMBOBOXINFO {
            cbSize: std::mem::size_of::<COMBOBOXINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: The offscreen diagnostic owns the combo and the initialized output buffers.
        // The native list handle is borrowed for the bitmap capture, then the guard closes it.
        unsafe {
            SendMessageW(combo, CB_SHOWDROPDOWN, 1, 0);
            ensure!(
                SendMessageW(combo, CB_GETDROPPEDSTATE, 0, 0) != 0,
                "Native dropdown did not open"
            );
            ensure!(GetComboBoxInfo(combo, &mut info) != 0, "Could not find the native dropdown");
            SetWindowPos(
                info.hwndList,
                std::ptr::null_mut(),
                -30000,
                -30000,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE,
            );
            ensure!(
                GetWindowRect(info.hwndList, &mut rect) != 0,
                "Could not measure the native dropdown"
            );
        }
        info.hwndList
    } else {
        window
    };
    capture_paint(rect.right - rect.left, rect.bottom - rect.top, path, |dc| {
        // SAFETY: The owned window reads the live capture DC only during this message.
        unsafe {
            SendMessageW(
                window,
                WM_PRINT,
                dc as usize,
                (PRF_CLIENT | PRF_NONCLIENT | PRF_CHILDREN | PRF_ERASEBKGND) as isize,
            );
        }
    })
}

pub(crate) fn capture_paint(
    width: i32,
    height: i32,
    path: &Path,
    paint: impl FnOnce(windows_sys::Win32::Graphics::Gdi::HDC),
) -> Result<()> {
    use std::io::Write;
    use windows_sys::Win32::Graphics::Gdi::*;
    struct Surface {
        dc: HDC,
        bitmap: HBITMAP,
        old: HGDIOBJ,
    }
    impl Drop for Surface {
        fn drop(&mut self) {
            // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match
            // their lengths. Owned GDI objects are restored/deselected before deletion;
            // stock/system objects remain borrowed.
            unsafe {
                if !self.old.is_null() {
                    SelectObject(self.dc, self.old);
                }
                if !self.bitmap.is_null() {
                    DeleteObject(self.bitmap);
                }
                DeleteDC(self.dc);
            }
        }
    }
    // SAFETY: The HWND is borrowed (or null for the screen); each acquired DC is released with the
    // same target and is not deleted as an owned compatible DC.
    let screen = unsafe { GetDC(std::ptr::null_mut()) };
    // SAFETY: Win32 accepts the borrowed source DC or null; the returned compatible DC is owned
    // here and is released with DeleteDC after selected objects are restored.
    let dc = unsafe { CreateCompatibleDC(screen) };
    // SAFETY: The HWND is borrowed (or null for the screen); each acquired DC is released with the
    // same target and is not deleted as an owned compatible DC.
    unsafe {
        ReleaseDC(std::ptr::null_mut(), screen);
    }
    ensure!(!dc.is_null(), "No dialog capture device");
    let mut surface = Surface {
        dc,
        bitmap: std::ptr::null_mut(),
        old: std::ptr::null_mut(),
    };
    let mut info = BITMAPINFO::default();
    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = width;
    info.bmiHeader.biHeight = -height;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    let mut bits = std::ptr::null_mut();
    surface.bitmap =
        // SAFETY: BITMAPINFO has the required initialized header and bounded dimensions; the
        // writable bits out-pointer is local. The returned bitmap is owned and remains alive until
        // it is deselected and deleted.
        unsafe { CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0) };
    ensure!(!surface.bitmap.is_null() && !bits.is_null(), "No dialog capture bitmap");
    // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match their
    // lengths. Owned GDI objects are restored/deselected before deletion; stock/system objects
    // remain borrowed.
    surface.old = unsafe { SelectObject(dc, surface.bitmap) };
    paint(dc);
    // SAFETY: Finish the pending GDI writes before reading the owned DIB.
    unsafe { GdiFlush() };
    let pixels =
        // SAFETY: The owned DIB exposes initialized width * height * 4 bytes; its bitmap remains
        // selected and alive through this UI-thread-only slice access. GdiFlush finishes native
        // writes first.
        unsafe { std::slice::from_raw_parts(bits.cast::<u8>(), (width * height * 4) as usize) };
    let mut header = Vec::new();
    header.extend(b"BM");
    header.extend((54 + pixels.len() as u32).to_le_bytes());
    header.extend([0u8; 4]);
    header.extend(54u32.to_le_bytes());
    header.extend(40u32.to_le_bytes());
    header.extend(width.to_le_bytes());
    header.extend((-height).to_le_bytes());
    header.extend(1u16.to_le_bytes());
    header.extend(32u16.to_le_bytes());
    header.extend([0u8; 24]);
    let mut file = fs::OpenOptions::new().create_new(true).write(true).open(path)?;
    file.write_all(&header)?;
    file.write_all(pixels)?;
    Ok(())
}

fn check_settings_pages(dialogs: &Dialogs, state: &State, directory: &Path) -> Result<()> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardState, IsWindowEnabled, SetKeyboardState, VK_CONTROL, VK_Z,
    };
    let window = state.window.get();
    // SAFETY: Only the diagnostic-owned sidebar and checkbox controls are synchronously queried/changed.
    unsafe {
        ensure!(
            SendDlgItemMessageW(window, SETTINGS_NAV, LVM_GETITEMCOUNT, 0, 0)
                == SETTINGS_PAGES.len() as isize
                && SendDlgItemMessageW(window, SETTINGS_NAV, LVM_GETGROUPCOUNT, 0, 0)
                    == SETTINGS_GROUPS.len() as isize,
            "Expected all Settings pages in four sidebar groups"
        );
        ensure!(GetDlgItem(window, 152).is_null(), "The legacy position dropdown is still present");
        let minimap = SETTINGS_PAGES
            .iter()
            .find_map(|&(page, _, label)| (label == "Minimap").then_some(page))
            .ok_or_else(|| anyhow::anyhow!("Missing Minimap settings page"))?;
        select_settings_page(window, minimap);
        for (id, label) in [
            (ZIPLINE_DISPLAY_HEADING, "Ziplines"),
            (ZIPLINE_PILLAR, "Zipline pillar"),
            (ZIPLINE_ROUTES, "Show routes"),
            (ZIPLINE_HIGHLIGHT, "Highlight ridden zipline"),
            (247, "Underground Caves"),
            (251, "Normal"),
            (253, "Depleted"),
        ] {
            let mut value = [0u16; 32];
            let length = GetDlgItemTextW(window, id, value.as_mut_ptr(), value.len() as i32);
            ensure!(
                String::from_utf16_lossy(&value[..length as usize]) == label,
                "Missing Minimap label {label}"
            );
        }
        let visible =
            |id| GetWindowLongPtrW(GetDlgItem(window, id), GWL_STYLE) as u32 & WS_VISIBLE != 0;
        ensure!(
            visible(ZIPLINE_ROUTES) && visible(ZIPLINE_HIGHLIGHT),
            "Zipline toggles are hidden"
        );
        ensure!(
            selected(state).minimap.zipline_routes_visible()
                && selected(state).minimap.ridden_zipline_highlight(),
            "Both zipline toggles should default to On"
        );
        SendDlgItemMessageW(window, ZIPLINE_ROUTES, BM_SETCHECK, BST_UNCHECKED as usize, 0);
        SendMessageW(window, WM_COMMAND, ZIPLINE_ROUTES as usize, 0);
        ensure!(
            !selected(state).minimap.zipline_routes_visible()
                && selected(state).minimap.ridden_zipline_highlight()
                && IsWindowEnabled(GetDlgItem(window, IDOK)) != 0,
            "Turning off zipline routes also changed the riding highlight"
        );
        capture(window, &directory.join("settings-minimap-zipline-highlight-only.bmp"))?;
        SendDlgItemMessageW(window, ZIPLINE_ROUTES, BM_SETCHECK, BST_CHECKED as usize, 0);
        SendMessageW(window, WM_COMMAND, ZIPLINE_ROUTES as usize, 0);
        SendDlgItemMessageW(window, ZIPLINE_HIGHLIGHT, BM_SETCHECK, BST_UNCHECKED as usize, 0);
        SendMessageW(window, WM_COMMAND, ZIPLINE_HIGHLIGHT as usize, 0);
        ensure!(
            selected(state).minimap.zipline_routes_visible()
                && !selected(state).minimap.ridden_zipline_highlight()
                && IsWindowEnabled(GetDlgItem(window, IDOK)) != 0,
            "Turning off the riding highlight also changed zipline routes"
        );
        SendDlgItemMessageW(window, ZIPLINE_HIGHLIGHT, BM_SETCHECK, BST_CHECKED as usize, 0);
        SendMessageW(window, WM_COMMAND, ZIPLINE_HIGHLIGHT as usize, 0);
        SendDlgItemMessageW(window, ZIPLINE_PILLAR, BM_SETCHECK, BST_UNCHECKED as usize, 0);
        SendMessageW(window, WM_COMMAND, ZIPLINE_PILLAR as usize, 0);
        let settings = selected(state).minimap;
        ensure!(
            !settings.landmarks[2]
                && settings.zipline_routes_visible()
                && settings.ridden_zipline_highlight(),
            "The nearest pillar setting changed the zipline lines"
        );
        SendDlgItemMessageW(window, ZIPLINE_PILLAR, BM_SETCHECK, BST_CHECKED as usize, 0);
        SendMessageW(window, WM_COMMAND, ZIPLINE_PILLAR as usize, 0);
        let cave_controls = [247, CAVE_TOGGLE, 250, 251, 252, 253];
        ensure!(cave_controls.into_iter().all(visible), "Underground Caves controls are hidden");
        ensure!(selected(state).minimap.underground_caves, "The cave switch should default to On");
        SendDlgItemMessageW(window, CAVE_TOGGLE, BM_SETCHECK, BST_UNCHECKED as usize, 0);
        SendMessageW(window, WM_COMMAND, CAVE_TOGGLE as usize, 0);
        ensure!(
            !selected(state).minimap.underground_caves
                && IsWindowEnabled(GetDlgItem(window, IDOK)) != 0,
            "The cave switch did not turn Off and enable Save"
        );
        capture(window, &directory.join("settings-minimap-caves-off.bmp"))?;
        SendDlgItemMessageW(window, CAVE_TOGGLE, BM_SETCHECK, BST_CHECKED as usize, 0);
        SendMessageW(window, WM_COMMAND, CAVE_TOGGLE as usize, 0);
        ensure!(selected(state).minimap.underground_caves, "The cave switch did not turn back On");
        select_settings_page(window, PANEL_LAYOUT_PAGE);
        ensure!(
            !cave_controls.into_iter().any(visible),
            "Underground Caves showed on a different page"
        );
        ensure!(
            GetWindowLongPtrW(GetDlgItem(window, LAYOUT_CHOICE), GWL_STYLE) as u32 & WS_VISIBLE
                != 0,
            "The Panel layout status is hidden",
        );
        let fixture_layout = crate::window::panel_layout::diagnostic_summary();
        for (label, choice, count) in [("Right", 1, 3), ("Custom", 2, 3), ("Left", 0, 3)] {
            state.context.layout_summary.set(crate::window::panel_layout::Summary {
                label,
                ..fixture_layout
            });
            refresh_panel_layout(state);
            ensure!(
                SendDlgItemMessageW(window, LAYOUT_CHOICE, CB_GETCURSEL, 0, 0) == choice
                    && SendDlgItemMessageW(window, LAYOUT_CHOICE, CB_GETCOUNT, 0, 0) == count,
                "The Layout dropdown did not reflect the saved layout"
            );
        }
        capture(window, &directory.join("settings-panel-layout.bmp"))?;
        let choose = |index| {
            SendDlgItemMessageW(window, LAYOUT_CHOICE, CB_SETCURSEL, index, 0);
            SendMessageW(
                window,
                WM_COMMAND,
                LAYOUT_CHOICE as usize | ((CBN_SELCHANGE as usize) << 16),
                0,
            );
        };
        let undo = GetDlgItem(window, LAYOUT_UNDO);
        ensure!(IsWindowEnabled(undo) == 0, "Undo should start disabled");
        choose(1);
        ensure!(
            state.pending_mode.get() == Some(Mode::Right)
                && IsWindowEnabled(GetDlgItem(window, IDOK)) != 0,
            "Selecting Right did not stage a layout change",
        );
        choose(2);
        ensure!(
            state.pending_mode.get() == Some(Mode::Custom)
                && IsWindowEnabled(GetDlgItem(window, IDOK)) != 0
                && GetWindowLongPtrW(GetDlgItem(window, LAYOUT_PREVIEW), GWL_STYLE) as u32
                    & WS_VISIBLE
                    != 0,
            "Selecting Custom with no saved positions must stage the choice and show the preview",
        );
        capture(window, &directory.join("settings-panel-layout-custom.bmp"))?;
        SendMessageW(undo, BM_CLICK, 0, 0);
        ensure!(
            state.pending_mode.get() == Some(Mode::Right),
            "Undo did not restore the previous preset"
        );
        SendMessageW(undo, BM_CLICK, 0, 0);
        ensure!(IsWindowEnabled(undo) == 0, "Undo remained enabled at the saved preset");
        let preview = GetDlgItem(window, LAYOUT_PREVIEW);
        ensure!(
            GetWindowLongPtrW(preview, GWL_STYLE) as u32 & WS_VISIBLE != 0,
            "The preview should stay visible for the Left preset",
        );
        let mut bounds = RECT::default();
        GetClientRect(preview, &mut bounds);
        let (_, panels) =
            current_layout_preview(state).unwrap().fit(layout_preview::graph_area(bounds));
        let timer = panels[0];
        let [x, y] = [(timer.left + timer.right) / 2, (timer.top + timer.bottom) / 2];
        let pack = |x, y| ((y as u16 as u32) << 16 | x as u16 as u32) as isize;
        SendMessageW(preview, WM_LBUTTONDOWN, 0, pack(x, y));
        SendMessageW(preview, WM_MOUSEMOVE, 0, pack(x + 42, y + 24));
        SendMessageW(preview, WM_LBUTTONUP, 0, pack(x + 42, y + 24));
        ensure!(
            state.pending_mode.get() == Some(Mode::Custom)
                && state.layout_draft.get().is_some()
                && IsWindowEnabled(GetDlgItem(window, IDOK)) != 0,
            "Dragging in the Settings preview did not stage a custom layout",
        );
        capture(window, &directory.join("settings-panel-layout-dragged.bmp"))?;
        let first_move = state.layout_draft.get();
        SendMessageW(preview, WM_LBUTTONDOWN, 0, pack(x + 42, y + 24));
        SendMessageW(preview, WM_MOUSEMOVE, 0, pack(x + 74, y + 36));
        SendMessageW(preview, WM_LBUTTONUP, 0, pack(x + 80, y + 42));
        ensure!(
            state.layout_draft.get() != first_move,
            "The second move did not change the layout"
        );
        let mut saved_keys = [0; 256];
        let mut control_only = [0; 256];
        control_only[VK_CONTROL as usize] = 0x80;
        ensure!(GetKeyboardState(saved_keys.as_mut_ptr()) != 0, "Keyboard state unavailable");
        ensure!(SetKeyboardState(control_only.as_ptr()) != 0, "Could not set Ctrl for the fixture");
        let mut shortcut = MSG {
            hwnd: GetDlgItem(window, LAYOUT_CHOICE),
            message: WM_KEYDOWN,
            wParam: VK_Z as usize,
            lParam: 1,
            ..MSG::default()
        };
        let handled = dialogs.translate(&shortcut);
        shortcut.lParam |= KEY_WAS_DOWN;
        let repeat_handled = dialogs.translate(&shortcut);
        let restored = SetKeyboardState(saved_keys.as_ptr());
        ensure!(restored != 0 && handled && repeat_handled, "Settings did not handle Ctrl+Z");
        ensure!(
            state.layout_draft.get() == first_move && IsWindowEnabled(undo) != 0,
            "Ctrl+Z must restore one completed move even when held",
        );
        SendMessageW(preview, WM_LBUTTONDOWN, 0, pack(x + 42, y + 24));
        SendMessageW(preview, WM_MOUSEMOVE, 0, pack(x + 80, y + 42));
        SendMessageW(preview, WM_CANCELMODE, 0, 0);
        ensure!(state.layout_draft.get() == first_move, "Cancelled drag changed the layout");
        SendMessageW(undo, BM_CLICK, 0, 0);
        ensure!(
            state.pending_mode.get().is_none()
                && state.layout_draft.get().is_none()
                && IsWindowEnabled(undo) == 0
                && IsWindowEnabled(GetDlgItem(window, IDOK)) == 0,
            "Undo did not stop at the saved layout",
        );
        let tooltips = state.settings_tooltips.get();
        ensure!(!tooltips.is_null(), "Settings hover help popup is missing");
        for &(ids, _) in setting_help::DESCRIPTIONS {
            for &id in ids {
                let mut tool = TTTOOLINFOW {
                    cbSize: size_of::<TTTOOLINFOW>() as u32,
                    uFlags: TTF_IDISHWND,
                    hwnd: window,
                    uId: GetDlgItem(window, id) as usize,
                    ..Default::default()
                };
                ensure!(
                    tool.uId != 0
                        && SendMessageW(tooltips, TTM_GETTOOLINFOW, 0, (&raw mut tool) as isize)
                            != 0,
                    "Settings control {id} has no tooltip"
                );
            }
        }
        for (page, toggle, fields, name) in [
            (
                1,
                180,
                &[170, 156, 194, WAVE_SELECT_ALL, 196, 197, 198, 199, 200, 201, 202][..],
                "wave",
            ),
            (BASE_ATTACK_PAGE, 225, &[226][..], "base-attack"),
            (2, 174, &[175, 181, 182, 183, 184, 185, 186, 192, 193][..], "compass"),
            (4, 187, &[188, 189, 190][..], "codex"),
            (6, 216, &[217, 218, 219, 220, 221, 222, 224][..], "rail-tooltip"),
        ] {
            select_settings_page(window, page);
            let sidebar = GetDlgItem(window, SETTINGS_NAV);
            let first = GetDlgItem(window, toggle);
            ensure!(
                GetNextDlgTabItem(window, sidebar, 0) == first
                    && GetNextDlgTabItem(window, first, 1) == sidebar,
                "Keyboard tab order did not follow the active Settings page"
            );
            capture(window, &directory.join(format!("settings-{name}.bmp")))?;
            SendDlgItemMessageW(window, toggle, BM_SETCHECK, BST_UNCHECKED as usize, 0);
            SendMessageW(window, WM_COMMAND, toggle as usize, 0);
            for id in fields {
                ensure!(
                    IsWindowEnabled(GetDlgItem(window, *id)) == 0,
                    "Disabled feature control remained enabled: {id}"
                );
            }
            ensure!(
                IsWindowEnabled(GetDlgItem(window, toggle)) != 0,
                "Feature toggle disabled itself"
            );
            SendDlgItemMessageW(window, toggle, BM_SETCHECK, BST_CHECKED as usize, 0);
            SendMessageW(window, WM_COMMAND, toggle as usize, 0);
            for id in fields {
                ensure!(
                    IsWindowEnabled(GetDlgItem(window, *id)) != 0,
                    "Enabled feature control stayed disabled: {id}"
                );
            }
        }
    }
    select_settings_page(window, updates::PAGE);
    // SAFETY: The owned diagnostic dialog exposes the active page's tab order and style bits.
    unsafe {
        ensure!(
            GetNextDlgTabItem(window, GetDlgItem(window, SETTINGS_NAV), 0)
                == GetDlgItem(window, updates::ON_STARTUP)
                && GetNextDlgTabItem(window, GetDlgItem(window, updates::ON_STARTUP), 0)
                    == GetDlgItem(window, updates::DAILY)
                && GetNextDlgTabItem(window, GetDlgItem(window, updates::DAILY), 0)
                    == GetDlgItem(window, updates::CHECK),
            "Updates should focus the startup and daily toggles before the manual check"
        );
        ensure!(
            GetWindowLongW(GetDlgItem(window, updates::RELEASE), GWL_STYLE) as u32 & WS_VISIBLE
                == 0,
            "Release notes appeared before an update was found"
        );
    }
    ensure!(
        checked(window, updates::ON_STARTUP) && !checked(window, updates::DAILY),
        "Startup checks should default on and daily checks off"
    );
    capture(window, &directory.join("settings-updates.bmp"))?;
    // SAFETY: The diagnostic owns these sidebar, dropdown and button handles and their geometry queries.
    unsafe {
        let layout = |id| -> Result<RECT> {
            let mut rect = RECT::default();
            ensure!(GetWindowRect(GetDlgItem(window, id), &mut rect) != 0, "Missing control {id}");
            Ok(rect)
        };
        // The diagnostic leaves the parent hidden, so inspect each child's own visibility style.
        let visible =
            |id| GetWindowLongW(GetDlgItem(window, id), GWL_STYLE) as u32 & WS_VISIBLE != 0;
        select_settings_page(window, 2);
        ensure!(!visible(204) && !visible(215), "Minimap controls leaked onto the Compass page");
        SendDlgItemMessageW(window, 174, BM_SETCHECK, BST_UNCHECKED as usize, 0);
        select_settings_page(window, 5);
        ensure!(
            !visible(174) && visible(204) && IsWindowEnabled(GetDlgItem(window, 204)) != 0,
            "Minimap view should be selectable on its own page"
        );
        let sidebar = layout(SETTINGS_NAV)?;
        let mut transparency_label = [0u16; 32];
        let count = GetDlgItemTextW(
            window,
            214,
            transparency_label.as_mut_ptr(),
            transparency_label.len() as i32,
        );
        ensure!(
            String::from_utf16_lossy(&transparency_label[..count as usize])
                == "&Transparency (0-100%)",
            "Minimap transparency label is incorrect"
        );
        let dropdown = layout(204)?;
        let save = layout(IDOK)?;
        ensure!(
            dropdown.top > sidebar.top
                && dropdown.left > sidebar.right
                && dropdown.bottom < save.top
                && dropdown.right <= layout(SETTINGS_PAGE_HEADING)?.right,
            "Minimap view does not fit beside the sidebar"
        );
        ensure!(checked(window, 205), "Minimap should default to on");
        ensure!(
            selected(state).recipe_tracker.position == preferences::RecipeSettings::LEFT_POSITION
                && IsWindowEnabled(GetDlgItem(window, 207)) == 0,
            "Minimap size should follow the default left pins"
        );
        let mut footer = RECT {
            top: SETTINGS_FOOTER,
            bottom: SETTINGS_FOOTER,
            ..RECT::default()
        };
        let mut origin = POINT::default();
        ensure!(
            MapDialogRect(window, &mut footer) != 0
                && windows_sys::Win32::Graphics::Gdi::ClientToScreen(window, &mut origin) != 0
                && layout(213)?.bottom < origin.y + footer.top,
            "Minimap status overlaps the footer separator"
        );
        capture(window, &directory.join("settings-minimap.bmp"))?;
        text(window, 213, "Waiting for the in-game map unlock.");
        capture(window, &directory.join("settings-minimap-status.bmp"))?;
        text(window, 213, "");
        state.context.layout_summary.set(crate::window::panel_layout::Summary {
            label: "Custom",
            shared_scale: false,
            preview: None,
            presets: [None; 2],
        });
        refresh_panel_layout(state);
        ensure!(
            IsWindowEnabled(GetDlgItem(window, 207)) != 0,
            "Independent minimap sizing is disabled"
        );
        SendDlgItemMessageW(window, 207, CB_SETCURSEL, 2, 0);
        text(window, 215, "35");
        SendDlgItemMessageW(window, 211, BM_SETCHECK, BST_UNCHECKED as usize, 0);
        let choices = selected(state);
        ensure!(
            !choices.compass_enabled
                && choices.minimap.enabled
                && choices.minimap.size == preferences::MinimapSize::Large
                && choices.minimap.landmarks == [true, true, false, true]
                && choices.minimap.transparency == 35
                && choices.minimap.alpha() == 166,
            "Minimap settings must work independently of Compass"
        );
        text(window, 215, "101");
        ensure!(selected(state).minimap.validate().is_err(), "Accepted out-of-range transparency");
        text(window, 215, "0");
        state.context.layout_summary.set(Default::default());
        refresh_panel_layout(state);
        SendDlgItemMessageW(window, 207, CB_SETCURSEL, 1, 0);
        SendDlgItemMessageW(window, 211, BM_SETCHECK, BST_CHECKED as usize, 0);
        SendDlgItemMessageW(window, 174, BM_SETCHECK, BST_CHECKED as usize, 0);

        ensure!(!visible(216) && !visible(221), "Rail controls leaked onto the Minimap page");
        select_settings_page(window, 6);
        ensure!(visible(216) && visible(221) && !visible(204), "Wrong Rail tooltip controls");
        ensure!(
            selected(state).rail_tooltip
                == preferences::RailTooltipSettings {
                    enabled: true,
                    aim_delay_ms: 250,
                    size: preferences::RailTooltipSize::Standard,
                    show_diagnostics: true,
                    show_endpoint_names: true,
                },
            "Rail tooltip defaults changed"
        );
        let size_combo = GetDlgItem(window, 220);
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_UP};
        SendMessageW(size_combo, WM_KEYDOWN, VK_DOWN as usize, 0);
        SendMessageW(size_combo, WM_KEYUP, VK_DOWN as usize, 0);
        ensure!(
            SendMessageW(size_combo, CB_GETCURSEL, 0, 0) == 2,
            "Down did not advance the native combo"
        );
        SendMessageW(size_combo, WM_KEYDOWN, VK_UP as usize, 0);
        SendMessageW(size_combo, WM_KEYUP, VK_UP as usize, 0);
        ensure!(
            SendMessageW(size_combo, CB_GETCURSEL, 0, 0) == 1,
            "Up did not return to the previous size"
        );
        capture_native(window, &directory.join("settings-dropdown.bmp"), Some(size_combo))?;
        text(window, 218, "149");
        ensure!(save_settings(state).is_err(), "Accepted a rail aim delay below the minimum");
        text(window, 218, "751");
        ensure!(save_settings(state).is_err(), "Accepted a rail aim delay above the maximum");
        text(window, 218, "750");
        SendDlgItemMessageW(window, 220, CB_SETCURSEL, 2, 0);
        SendMessageW(window, WM_COMMAND, 220 | ((CBN_SELCHANGE as usize) << 16), 0);
        SendDlgItemMessageW(window, 221, BM_CLICK, 0, 0);
        SendDlgItemMessageW(window, 224, BM_CLICK, 0, 0);
        let rail = selected(state).rail_tooltip;
        ensure!(
            rail.enabled
                && rail.aim_delay_ms == 750
                && !rail.show_diagnostics
                && !rail.show_endpoint_names
                && rail.size == preferences::RailTooltipSize::Large
                && rail.validate().is_ok()
                && IsWindowEnabled(GetDlgItem(window, IDOK)) != 0,
            "Rail tooltip edits did not update settings"
        );
        text(window, 218, "250");
        SendDlgItemMessageW(window, 220, CB_SETCURSEL, 1, 0);
        SendDlgItemMessageW(window, 221, BM_CLICK, 0, 0);
        SendDlgItemMessageW(window, 224, BM_CLICK, 0, 0);
    }
    // SAFETY: The diagnostic owns the checkboxes; all message parameters are scalars.
    unsafe {
        select_settings_page(window, 1);
        let aggregate = || SendDlgItemMessageW(window, WAVE_SELECT_ALL, BM_GETCHECK, 0, 0) as u32;
        ensure!(aggregate() == BST_CHECKED, "All stages should start selected");
        SendDlgItemMessageW(window, WAVE_SELECT_ALL, BM_CLICK, 0, 0);
        ensure!(aggregate() == BST_UNCHECKED, "Bulk clear did not update the aggregate");
        ensure!(
            !WAVE_STAGE_FIELDS.into_iter().any(|id| checked(window, id)),
            "Bulk clear missed a stage"
        );
        ensure!(selected(state).wave_enabled, "Clearing stages disabled the timer itself");
        SendDlgItemMessageW(window, 197, BM_CLICK, 0, 0);
        ensure!(aggregate() == BST_INDETERMINATE, "One selected stage should be mixed");
        let stages = selected(state).wave_stages;
        ensure!(stages.shows("PRE-WAVE") && !stages.shows("STABLE"), "Wrong stage selection");
        ensure!(IsWindowEnabled(GetDlgItem(window, IDOK)) != 0, "Stage change did not enable Save");
        SendDlgItemMessageW(window, WAVE_SELECT_ALL, BM_CLICK, 0, 0);
        ensure!(aggregate() == BST_CHECKED, "Bulk select did not update the aggregate");
        ensure!(
            WAVE_STAGE_FIELDS.into_iter().all(|id| checked(window, id)),
            "Bulk select missed a stage"
        );
    }
    ensure!(
        selected(state).compass == preferences::CompassSettings::default(),
        "Arrival defaults changed"
    );
    // SAFETY: The dropdown and the Save button belong to the diagnostic window.
    unsafe {
        ensure!(SendDlgItemMessageW(window, 193, CB_GETCOUNT, 0, 0) == 2, "Compass mode count");
        SendDlgItemMessageW(window, 193, CB_SETCURSEL, 0, 0);
        SendMessageW(window, WM_COMMAND, 193 | ((CBN_SELCHANGE as usize) << 16), 0);
        ensure!(!selected(state).compass.wait_for_map, "From the start mode did not update");
        ensure!(IsWindowEnabled(GetDlgItem(window, IDOK)) != 0, "Compass mode did not enable Save");
        SendDlgItemMessageW(window, 193, CB_SETCURSEL, 1, 0);
    }
    text(window, 183, "50");
    text(window, 185, "40");
    ensure!(save_settings(state).is_err(), "Reversed arrival distances were saved");
    ensure!(!state.context.preferences_path.exists(), "Invalid arrival changed preferences");
    text(window, 183, "25");
    text(window, 185, "35");
    // SAFETY: The diagnostic owns these native controls; all parameters are scalars.
    unsafe {
        SendDlgItemMessageW(window, 181, BM_SETCHECK, BST_UNCHECKED as usize, 0);
        SendMessageW(window, WM_COMMAND, 181, 0);
        ensure!(
            IsWindowEnabled(GetDlgItem(window, 183)) == 0,
            "Arrival toggle did not disable distances"
        );
        SendDlgItemMessageW(window, 181, BM_SETCHECK, BST_CHECKED as usize, 0);
        SendMessageW(window, WM_COMMAND, 181, 0);
        select_settings_page(window, 0);
    }
    dirty(state);
    Ok(())
}
