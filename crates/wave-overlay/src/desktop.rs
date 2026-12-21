//! User-scoped shell integration for Windows startup and desktop shortcuts.
pub(crate) mod panel;
mod startup;
pub(crate) use startup::{Registration as StartupRegistration, has_package_identity};

use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::{OsStr, OsString},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
            CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, STGM_READ,
        },
        UI::Shell::{IShellLinkW, ShellLink},
    },
    core::{Interface, PCWSTR},
};
use windows_sys::Win32::{
    Foundation::*,
    System::Registry::*,
    UI::{
        Shell::{FOLDERID_Desktop, SHGetKnownFolderPath, ShellExecuteW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

pub fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}
fn checked(code: u32) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(code as i32).into())
    }
}
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: Registry strings are terminated and live for each call; output pointers reference
        // initialized writable storage, and data lengths match the allocated slices. Opened keys
        // are owned and closed by Key.
        unsafe {
            RegCloseKey(self.0);
        }
    }
}
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "StarRuptureOverlay";
pub const WINDOWS_STARTUP_ARG: &str = "--windows-startup";
pub fn startup_value() -> Result<Option<Vec<u16>>> {
    let mut size = 0;
    // SAFETY: Registry strings are terminated and live for each call; output pointers reference
    // initialized writable storage, and data lengths match the allocated slices. Opened keys are
    // owned and closed by Key.
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(RUN).as_ptr(),
            wide(VALUE).as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if code == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    checked(code)?;
    ensure!(size <= 65536 && size % 2 == 0, "Invalid startup registration");
    let mut value = vec![0u16; size as usize / 2];
    // SAFETY: Registry strings are terminated and live for each call; output pointers reference
    // initialized writable storage, and data lengths match the allocated slices. Opened keys are
    // owned and closed by Key.
    checked(unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(RUN).as_ptr(),
            wide(VALUE).as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut size,
        )
    })?;
    value.truncate(size as usize / 2);
    Ok(Some(value))
}
pub fn set_startup(value: Option<&[u16]>) -> Result<()> {
    let mut key = std::ptr::null_mut();
    // SAFETY: Registry strings are terminated and live for each call; output pointers reference
    // initialized writable storage, and data lengths match the allocated slices. Opened keys are
    // owned and closed by Key.
    checked(unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            wide(RUN).as_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut key,
            std::ptr::null_mut(),
        )
    })?;
    let key = Key(key);
    match value {
        // SAFETY: Registry strings are terminated and live for each call; output pointers reference
        // initialized writable storage, and data lengths match the allocated slices. Opened keys
        // are owned and closed by Key.
        Some(value) => checked(unsafe {
            RegSetValueExW(
                key.0,
                wide(VALUE).as_ptr(),
                0,
                REG_SZ,
                value.as_ptr().cast(),
                std::mem::size_of_val(value) as u32,
            )
        }),
        None => {
            // SAFETY: Registry strings are terminated and live for each call; output pointers
            // reference initialized writable storage, and data lengths match the allocated slices.
            // Opened keys are owned and closed by Key.
            let code = unsafe { RegDeleteValueW(key.0, wide(VALUE).as_ptr()) };
            if code == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                checked(code)
            }
        }
    }
}

/// Windows command-line quoting preserves embedded quotes and trailing slashes.
fn quote(value: &OsStr) -> Vec<u16> {
    let mut output = vec![b'"' as u16];
    let mut slashes = 0;
    for unit in value.encode_wide() {
        if unit == b'\\' as u16 {
            slashes += 1;
            continue;
        }
        if unit == b'"' as u16 {
            output.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2 + 1));
        } else {
            output.extend(std::iter::repeat_n(b'\\' as u16, slashes));
        }
        slashes = 0;
        output.push(unit);
    }
    output.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2));
    output.push(b'"' as u16);
    output
}
pub fn arguments(config: Option<&Path>, launch: bool) -> OsString {
    let mut output = Vec::new();
    if launch {
        output.extend("--launch-game".encode_utf16());
    }
    if let Some(path) = config {
        if !output.is_empty() {
            output.push(b' ' as u16);
        }
        output.extend("--config ".encode_utf16());
        output.extend(quote(path.as_os_str()));
    }
    OsString::from_wide(&output)
}
pub fn startup_command(config: Option<&Path>) -> Result<Vec<u16>> {
    let mut output = quote(std::env::current_exe()?.as_os_str());
    output.push(u16::from(b' '));
    output.extend(WINDOWS_STARTUP_ARG.encode_utf16());
    let args = arguments(config, false);
    if !args.is_empty() {
        output.push(b' ' as u16);
        output.extend(args.encode_wide());
    }
    finish_startup_command(output)
}

fn finish_startup_command(mut output: Vec<u16>) -> Result<Vec<u16>> {
    ensure!(
        output.len() <= 260,
        "Startup command exceeds Windows' 260-character limit. Move the app or configuration to a shorter path."
    );
    output.push(0);
    Ok(output)
}

fn relocated_startup_command(value: &[u16], executable: &Path) -> Result<Option<Vec<u16>>> {
    let quote_unit = u16::from(b'"');
    let command = value.split(|&unit| unit == 0).next().unwrap_or_default();
    let Some(rest) = command.strip_prefix(&[quote_unit]) else {
        return Ok(None);
    };
    let Some(end) = rest.iter().position(|&unit| unit == quote_unit) else {
        return Ok(None);
    };
    let (target, suffix) = rest.split_at(end);
    let target = OsString::from_wide(target);
    let startup_flag: Vec<u16> = format!(" {WINDOWS_STARTUP_ARG}").encode_utf16().collect();
    let suffix = &suffix[1..];
    let marked = suffix.strip_prefix(startup_flag.as_slice());
    let config = marked.unwrap_or(suffix);
    let config_prefix: Vec<u16> = " --config ".encode_utf16().collect();
    if !owned_executable(&target)
        || (marked.is_some() && paths_match(&target, executable))
        || (!config.is_empty() && !config.starts_with(&config_prefix))
    {
        return Ok(None);
    }
    let mut updated = quote(executable.as_os_str());
    updated.extend_from_slice(&startup_flag);
    updated.extend_from_slice(config);
    finish_startup_command(updated).map(Some)
}

fn refresh_startup_target(executable: &Path) -> Result<()> {
    if let Some(previous) = startup_value()?
        && let Some(updated) = relocated_startup_command(&previous, executable)?
        && startup_value()?.as_deref() == Some(previous.as_slice())
    {
        set_startup(Some(&updated))?;
    }
    Ok(())
}

pub fn refresh_launch_targets() {
    let executable = match std::env::current_exe() {
        Ok(executable) => executable,
        Err(error) => {
            eprintln!("Could not locate the overlay to refresh Windows launch targets: {error}");
            return;
        }
    };
    if !startup::has_package_identity()
        && let Err(error) = refresh_startup_target(&executable)
    {
        eprintln!("Could not update Start with Windows: {error:#}");
    }
    if let Err(error) = shortcut_path().and_then(|path| refresh_shortcut_target(&path, &executable))
    {
        eprintln!("Could not update the desktop shortcut: {error:#}");
    }
}

struct Com;
impl Com {
    fn initialize() -> Result<Self> {
        // SAFETY: COM initialization and its matching successful-initialization guard are confined
        // to this thread; CoUninitialize runs only for that guard.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
        }
        Ok(Self)
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: COM initialization and its matching successful-initialization guard are confined
        // to this thread; CoUninitialize runs only for that guard.
        unsafe {
            CoUninitialize();
        }
    }
}

pub fn shortcut_path() -> Result<PathBuf> {
    let mut raw = std::ptr::null_mut();
    let result =
        // SAFETY: The known-folder GUID is static and the output pointer is writable; success
        // yields a terminated COM-task allocation copied and freed by shortcut_path.
        unsafe { SHGetKnownFolderPath(&FOLDERID_Desktop, 0, std::ptr::null_mut(), &mut raw) };
    ensure!(result >= 0, "Could not find the user's Desktop ({result:#x})");
    let mut size = 0;
    // SAFETY: Successful SHGetKnownFolderPath returns a CoTaskMem-allocated, NUL-terminated UTF-16
    // buffer; copy its contents before freeing that allocation exactly once.
    unsafe {
        while *raw.add(size) != 0 {
            size += 1;
        }
        let path = PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(raw, size)));
        windows::Win32::System::Com::CoTaskMemFree(Some(raw.cast()));
        Ok(path.join("Play StarRupture with Overlay.lnk"))
    }
}
const SHORTCUT_DESCRIPTION: &str = "Start StarRupture with StarRupture Overlay";
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShortcutState {
    #[default]
    Missing,
    Current,
    OtherCopy,
    Other,
}
impl ShortcutState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Missing => "No shortcut created",
            Self::Current => "Desktop shortcut created",
            Self::OtherCopy => "Shortcut points to another copy",
            Self::Other => "A different shortcut uses this name",
        }
    }
    pub fn action(self) -> &'static str {
        match self {
            Self::Current => "Remove shortcut",
            Self::OtherCopy => "Update shortcut",
            _ => "Create shortcut",
        }
    }
}
fn paths_match(target: &OsStr, executable: &Path) -> bool {
    target.to_string_lossy().eq_ignore_ascii_case(&executable.to_string_lossy())
}

fn owned_executable(target: &OsStr) -> bool {
    let path = Path::new(target);
    path.is_absolute()
        && path.file_name().is_some_and(|name| {
            ["starrupture-overlay.exe", "starrupture-wave-overlay.exe"]
                .iter()
                .any(|known| name.to_string_lossy().eq_ignore_ascii_case(known))
        })
}

struct Shortcut {
    target: OsString,
    arguments: OsString,
    description: OsString,
}

fn shortcut_identity(
    target: &OsStr,
    args: &OsStr,
    description: &OsStr,
    executable: &Path,
    config: Option<&Path>,
) -> ShortcutState {
    if args != arguments(config, true) {
        return ShortcutState::Other;
    }
    if paths_match(target, executable) {
        return ShortcutState::Current;
    }
    if owned_executable(target) && description == OsStr::new(SHORTCUT_DESCRIPTION) {
        ShortcutState::OtherCopy
    } else {
        ShortcutState::Other
    }
}
pub fn shortcut_state(path: &Path, config: Option<&Path>) -> Result<ShortcutState> {
    if !path.try_exists()? {
        return Ok(ShortcutState::Missing);
    }
    let shortcut = read_shortcut(path)?;
    Ok(shortcut_identity(
        &shortcut.target,
        &shortcut.arguments,
        &shortcut.description,
        &std::env::current_exe()?,
        config,
    ))
}

fn read_shortcut(path: &Path) -> Result<Shortcut> {
    let _com = Com::initialize()?;
    // SAFETY: The apartment COM guard lives through these calls; the ShellLink interfaces are owned
    // values and UTF-16 input/output buffers remain valid for every synchronous method.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let persist: IPersistFile = link.cast()?;
        persist.Load(PCWSTR(wide(path).as_ptr()), STGM_READ)?;
        let mut target = vec![0; 32768];
        let mut args = vec![0; 32768];
        let mut description = vec![0; 32768];
        link.GetPath(&mut target, std::ptr::null_mut(), 0)?;
        link.GetArguments(&mut args)?;
        link.GetDescription(&mut description)?;
        let string = |buffer: &[u16]| {
            OsString::from_wide(
                &buffer[..buffer.iter().position(|u| *u == 0).unwrap_or(buffer.len())],
            )
        };
        Ok(Shortcut {
            target: string(&target),
            arguments: string(&args),
            description: string(&description),
        })
    }
}
fn refresh_shortcut_target(path: &Path, executable: &Path) -> Result<()> {
    if !path.try_exists()? {
        return Ok(());
    }
    let previous = std::fs::read(path)?;
    let shortcut = read_shortcut(path)?;
    let args = shortcut.arguments.to_string_lossy();
    if owned_executable(&shortcut.target)
        && shortcut.description == OsStr::new(SHORTCUT_DESCRIPTION)
        && !paths_match(&shortcut.target, executable)
        && (args == "--launch-game" || args.starts_with("--launch-game --config "))
    {
        replace_shortcut(path, executable, &shortcut.arguments, Some(&previous))?;
    }
    Ok(())
}

pub fn toggle_shortcut(config: Option<&Path>) -> Result<bool> {
    toggle_shortcut_at(&shortcut_path()?, config)
}
fn toggle_shortcut_at(path: &Path, config: Option<&Path>) -> Result<bool> {
    let state = shortcut_state(path, config)?;
    if state == ShortcutState::Current {
        std::fs::remove_file(path)?;
        return Ok(false);
    }
    ensure!(
        state != ShortcutState::Other,
        "A different shortcut already uses this name. Rename it before creating this shortcut."
    );
    let previous = if state == ShortcutState::OtherCopy {
        Some(std::fs::read(path)?)
    } else {
        None
    };
    let executable = std::env::current_exe()?;
    replace_shortcut(path, &executable, &arguments(config, true), previous.as_deref())?;
    Ok(true)
}

fn replace_shortcut(
    path: &Path,
    executable: &Path,
    args: &OsStr,
    previous: Option<&[u8]>,
) -> Result<()> {
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    ensure!(!temporary.try_exists()?, "A temporary shortcut already exists");
    let result = (|| -> Result<()> {
        save_shortcut(&temporary, executable, args)?;
        let flags = if let Some(previous) = previous {
            ensure!(
                std::fs::read(path)? == previous,
                "Desktop shortcut changed; reopen Settings and try again."
            );
            windows_sys::Win32::Storage::FileSystem::MOVEFILE_REPLACE_EXISTING
        } else {
            0
        };
        ensure!(
            // SAFETY: Both paths are terminated UTF-16 buffers retained through the call; flags
            // operate only on the owned temporary and explicitly selected destination file.
            unsafe {
                windows_sys::Win32::Storage::FileSystem::MoveFileExW(
                    wide(&temporary).as_ptr(),
                    wide(path).as_ptr(),
                    flags,
                )
            } != 0,
            "Could not update shortcut: {}",
            std::io::Error::last_os_error()
        );
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}
fn save_shortcut(path: &Path, executable: &Path, args: &OsStr) -> Result<()> {
    let _com = Com::initialize()?;
    // SAFETY: The apartment COM guard lives through these calls; the ShellLink interfaces are owned
    // values and UTF-16 input/output buffers remain valid for every synchronous method.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(PCWSTR(wide(executable).as_ptr()))?;
        link.SetArguments(PCWSTR(wide(args).as_ptr()))?;
        link.SetWorkingDirectory(PCWSTR(
            wide(executable.parent().context("Application directory unavailable")?).as_ptr(),
        ))?;
        link.SetIconLocation(PCWSTR(wide(executable).as_ptr()), 0)?;
        link.SetDescription(PCWSTR(wide(SHORTCUT_DESCRIPTION).as_ptr()))?;
        let persist: IPersistFile = link.cast()?;
        persist.Save(PCWSTR(wide(path).as_ptr()), true)?;
    }
    Ok(())
}
pub fn open(owner: HWND, target: impl AsRef<OsStr>) -> Result<()> {
    let _com = Com::initialize()?;
    // SAFETY: The shell operation and target are terminated UTF-16 buffers live for this call; the
    // owner HWND is borrowed and no Rust allocation is handed to the shell.
    let result = unsafe {
        ShellExecuteW(
            owner,
            wide("open").as_ptr(),
            wide(target).as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if result <= 32 {
        bail!("Windows could not open the requested item (error {result})");
    }
    Ok(())
}
pub fn launch_game(owner: HWND) -> Result<()> {
    open(owner, "steam://rungameid/1631270").context(
        "Could not launch StarRupture through Steam. Check that Steam and the game are installed.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shell_link_round_trip_and_unrelated_file_protection() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../local/shortcut-tests")
            .join(std::process::id().to_string());
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("Play StarRupture with Overlay.lnk");
        let config = root.join("Config with spaces.json");
        assert!(toggle_shortcut_at(&path, Some(&config)).unwrap());
        assert_eq!(shortcut_state(&path, Some(&config)).unwrap(), ShortcutState::Current);
        assert_eq!(shortcut_state(&path, None).unwrap(), ShortcutState::Other);
        assert!(!toggle_shortcut_at(&path, Some(&config)).unwrap());
        assert!(!path.exists());
        std::fs::write(&path, b"Unrelated file").unwrap();
        assert!(toggle_shortcut_at(&path, Some(&config)).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"Unrelated file");
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn older_and_missing_version_targets_can_be_updated_then_removed() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../local/shortcut-tests")
            .join(format!("upgrade-{}", std::process::id()));
        let old = root.join("old version");
        std::fs::create_dir_all(&old).unwrap();
        let path = root.join("Play StarRupture with Overlay.lnk");
        let config = root.join("Settings with spaces.json");
        for name in
            ["starrupture-wave-overlay.exe", "starrupture-overlay.exe", "STARRUPTURE-OVERLAY.EXE"]
        {
            let target = old.join(name);
            assert!(!target.exists());
            save_shortcut(&path, &target, &arguments(Some(&config), true)).unwrap();
            assert_eq!(shortcut_state(&path, Some(&config)).unwrap(), ShortcutState::OtherCopy);
            let before = std::fs::read(&path).unwrap();
            // A failed replacement leaves the previous shortcut intact.
            let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
            std::fs::write(&temporary, b"already in use").unwrap();
            assert!(toggle_shortcut_at(&path, Some(&config)).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), before);
            assert_eq!(std::fs::read(&temporary).unwrap(), b"already in use");
            std::fs::remove_file(temporary).unwrap();
            // First click updates; it must not remove the link as a toggle would.
            assert!(toggle_shortcut_at(&path, Some(&config)).unwrap());
            assert!(path.exists());
            assert_eq!(shortcut_state(&path, Some(&config)).unwrap(), ShortcutState::Current);
            assert!(!toggle_shortcut_at(&path, Some(&config)).unwrap());
            assert_eq!(shortcut_state(&path, Some(&config)).unwrap(), ShortcutState::Missing);
        }
        std::fs::remove_dir(old).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn unrelated_links_and_other_configuration_profiles_are_preserved() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../local/shortcut-tests")
            .join(format!("foreign-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("Play StarRupture with Overlay.lnk");
        let target = root.join("starrupture-overlay.exe");
        let config = root.join("different.json");
        save_shortcut(&path, &target, &arguments(Some(&config), true)).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert_eq!(shortcut_state(&path, None).unwrap(), ShortcutState::Other);
        assert!(toggle_shortcut_at(&path, None).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        save_shortcut(&path, &target, &arguments(None, true)).unwrap();
        let _com = Com::initialize().unwrap();
        // SAFETY: The apartment COM guard lives through these calls; the ShellLink interfaces are
        // owned values and UTF-16 input/output buffers remain valid for every synchronous method.
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            let persist: IPersistFile = link.cast().unwrap();
            persist.Load(PCWSTR(wide(&path).as_ptr()), STGM_READ).unwrap();
            link.SetDescription(PCWSTR(wide("Unrelated shortcut").as_ptr())).unwrap();
            persist.Save(PCWSTR(wide(&path).as_ptr()), true).unwrap();
        }
        let before = std::fs::read(&path).unwrap();
        assert_eq!(shortcut_state(&path, None).unwrap(), ShortcutState::Other);
        assert!(toggle_shortcut_at(&path, None).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn startup_refresh_marks_legacy_entries_and_preserves_configuration() {
        let executable = Path::new(r"C:\New copy\starrupture-overlay.exe");
        let previous = wide(
            r#""C:\Old copy\starrupture-wave-overlay.exe" --config "D:\My Settings\overlay.json""#,
        );
        let expected = wide(
            r#""C:\New copy\starrupture-overlay.exe" --windows-startup --config "D:\My Settings\overlay.json""#,
        );
        assert_eq!(
            relocated_startup_command(&previous, executable).unwrap(),
            Some(expected.clone())
        );
        assert_eq!(relocated_startup_command(&expected, executable).unwrap(), None);
        let legacy_current = wide(r#""C:\New copy\starrupture-overlay.exe""#);
        let updated_current = wide(r#""C:\New copy\starrupture-overlay.exe" --windows-startup"#);
        assert_eq!(
            relocated_startup_command(&legacy_current, executable).unwrap(),
            Some(updated_current)
        );
        let marked_old = wide(
            r#""C:\Old copy\starrupture-overlay.exe" --windows-startup --config "D:\My Settings\overlay.json""#,
        );
        assert_eq!(relocated_startup_command(&marked_old, executable).unwrap(), Some(expected));
        let foreign = wide(r#""C:\Old copy\another-program.exe""#);
        assert_eq!(relocated_startup_command(&foreign, executable).unwrap(), None);
    }

    #[test]
    fn launch_refresh_retargets_only_owned_shortcuts_and_keeps_their_arguments() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../local/shortcut-tests")
            .join(format!("refresh-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("Play StarRupture with Overlay.lnk");
        let target = root.join("starrupture-overlay.exe");
        let config = root.join("Different config.json");
        let args = arguments(Some(&config), true);
        let executable = std::env::current_exe().unwrap();
        refresh_shortcut_target(&path, &executable).unwrap();
        assert!(!path.exists());
        save_shortcut(&path, &target, &args).unwrap();
        refresh_shortcut_target(&path, &executable).unwrap();
        let shortcut = read_shortcut(&path).unwrap();
        assert!(paths_match(&shortcut.target, &executable));
        assert_eq!(shortcut.arguments, args);
        save_shortcut(&path, &target, OsStr::new("--different-action")).unwrap();
        let before = std::fs::read(&path).unwrap();
        refresh_shortcut_target(&path, &executable).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), before);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn startup_never_launches_the_game_and_quotes_configuration_paths() {
        let path = Path::new(r"D:\My config\overlay.json");
        assert_eq!(
            arguments(Some(path), false),
            OsString::from(r#"--config "D:\My config\overlay.json""#)
        );
        assert_eq!(arguments(None, true), OsString::from("--launch-game"));
        assert!(
            arguments(Some(path), true).to_string_lossy().starts_with("--launch-game --config ")
        );
        assert_eq!(
            OsString::from_wide(&quote(OsStr::new("ends\\"))),
            OsString::from("\"ends\\\\\"")
        );
        assert_eq!(OsString::from_wide(&quote(OsStr::new("a\"b"))), OsString::from("\"a\\\"b\""));
    }
}
