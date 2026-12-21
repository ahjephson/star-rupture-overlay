//! Per-user preferences are initialized on first launch and updated through Settings.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt};
use std::{
    cell::Cell,
    fmt::{self, Write as _},
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::ERROR_SHARING_VIOLATION,
    Storage::FileSystem::{
        DELETE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, MOVEFILE_REPLACE_EXISTING,
        MOVEFILE_WRITE_THROUGH, MoveFileExW,
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GameExit {
    #[default]
    KeepRunning,
    Ask,
    Exit,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Preferences {
    #[serde(default)]
    pub(crate) format_version: u8,
    pub compass_enabled: bool,
    pub codex_enabled: bool,
    pub codex_shortcut: CodexShortcut,
    pub wave_enabled: bool,
    pub raid_enabled: bool,
    pub raid_estimate: bool,
    pub wave_stages: WaveStages,
    pub startup_notification: bool,
    pub check_updates_on_startup: bool,
    pub check_updates_daily: bool,
    pub compass: CompassSettings,
    pub minimap: MinimapSettings,
    pub rail_tooltip: RailTooltipSettings,
    pub countdown_format: starrupture_observation_model::wave::CountdownFormat,
    pub game_exit: GameExit,
    pub recipe_tracker: RecipeSettings,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct WaveStages {
    pub stable: bool,
    pub pre_wave: bool,
    pub approaching: bool,
    pub incinerating: bool,
    pub cooling: bool,
    pub growback: bool,
    pub fadeout: bool,
}
impl Default for WaveStages {
    fn default() -> Self {
        Self {
            stable: true,
            pre_wave: true,
            approaching: true,
            incinerating: true,
            cooling: true,
            growback: true,
            fadeout: true,
        }
    }
}
impl WaveStages {
    pub fn shows(self, stage: &str) -> bool {
        match stage {
            "STABLE" => self.stable,
            "PRE-WAVE" => self.pre_wave,
            "APPROACHING" => self.approaching,
            "INCINERATING" => self.incinerating,
            "COOLING" => self.cooling,
            "GROWBACK" => self.growback,
            "FADEOUT" => self.fadeout,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct CompassSettings {
    #[serde(skip_serializing)]
    pub minimap_view: Option<MinimapView>,
    pub wait_for_map: bool,
    pub arrival_enabled: bool,
    pub arrival_metres: u16,
    pub departure_metres: u16,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MinimapView {
    #[default]
    NorthUp,
    HeadingUp,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MinimapSize {
    Small,
    #[default]
    Medium,
    Large,
}
impl MinimapSize {
    pub fn percent(self) -> i32 {
        match self {
            Self::Small => 85,
            Self::Medium => 100,
            Self::Large => 120,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct MinimapSettings {
    pub enabled: bool,
    pub view: MinimapView,
    pub size: MinimapSize,
    pub transparency: u16,
    pub hide_fog_of_war: bool,
    pub landmarks: [bool; 4],
    #[serde(default)]
    pub show_zipline_routes: Option<bool>,
    #[serde(default)]
    pub highlight_ridden_zipline: Option<bool>,
    pub underground_caves: bool,
}
impl Default for MinimapSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            view: MinimapView::NorthUp,
            size: MinimapSize::Medium,
            transparency: 0,
            hide_fog_of_war: false,
            landmarks: [true; 4],
            show_zipline_routes: Some(true),
            highlight_ridden_zipline: Some(true),
            underground_caves: true,
        }
    }
}

impl MinimapSettings {
    pub fn zipline_routes_visible(self) -> bool {
        self.show_zipline_routes.unwrap_or(self.landmarks[2])
    }

    pub fn ridden_zipline_highlight(self) -> bool {
        self.highlight_ridden_zipline.unwrap_or(self.landmarks[2])
    }

    pub fn validate(self) -> Result<()> {
        ensure!(self.transparency <= 100, "Enter a minimap transparency between 0 and 100.");
        Ok(())
    }

    pub fn alpha(self) -> u8 {
        ((100u16.saturating_sub(self.transparency) * 255 + 50) / 100) as u8
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RailTooltipSize {
    Small,
    #[default]
    Standard,
    Large,
}

impl RailTooltipSize {
    pub fn scale(self) -> f64 {
        match self {
            Self::Small => 0.85,
            Self::Standard => 1.0,
            Self::Large => 1.2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct RailTooltipSettings {
    pub enabled: bool,
    pub aim_delay_ms: u16,
    pub size: RailTooltipSize,
    pub show_diagnostics: bool,
    pub show_endpoint_names: bool,
}

impl Default for RailTooltipSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            aim_delay_ms: 250,
            size: RailTooltipSize::Standard,
            show_diagnostics: true,
            show_endpoint_names: true,
        }
    }
}

impl RailTooltipSettings {
    pub fn validate(self) -> Result<()> {
        ensure!(
            (150..=750).contains(&self.aim_delay_ms),
            "Enter a rail tooltip aim delay between 150 and 750 ms."
        );
        Ok(())
    }
}

impl Default for CompassSettings {
    fn default() -> Self {
        Self {
            minimap_view: None,
            wait_for_map: true,
            arrival_enabled: true,
            arrival_metres: 25,
            departure_metres: 35,
        }
    }
}
impl CompassSettings {
    pub fn allows_map_state(self, unlocked: Option<bool>) -> bool {
        !self.wait_for_map || unlocked == Some(true)
    }

    pub fn validate(self) -> Result<()> {
        ensure!(
            (1..=1000).contains(&self.arrival_metres),
            "Arrival distance must be between 1 and 1,000 metres."
        );
        ensure!(
            self.departure_metres > self.arrival_metres && self.departure_metres <= 1500,
            "Departure distance must be greater than arrival distance and no more than 1,500 metres."
        );
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct RecipeSettings {
    pub enabled: bool,
    pub double_click_pin: bool,
    pub remember_guest_pins: bool,
    pub key: u16,
    pub modifiers: u16,
    pub position: u8,
    pub scale: u16,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct CodexShortcut {
    pub key: u16,
    pub modifiers: u16,
}
impl Default for CodexShortcut {
    fn default() -> Self {
        Self {
            key: u16::from(b'K'),
            modifiers: 0,
        }
    }
}
impl CodexShortcut {
    pub fn validate(self) -> Result<()> {
        validate_shortcut_key(self.key)?;
        ensure!(self.modifiers & !7 == 0, "Use Alt, Ctrl or Shift in the shortcut.");
        Ok(())
    }
}

fn validate_shortcut_key(key: u16) -> Result<()> {
    ensure!(
        (0x30..=0x39).contains(&key)
            || (0x41..=0x5a).contains(&key)
            || (0x70..=0x7a).contains(&key),
        "Choose a letter, top-row number or F1–F11 shortcut."
    );
    Ok(())
}
impl Preferences {
    pub fn codex_shortcut_conflicts(self) -> bool {
        self.codex_enabled
            && self.recipe_tracker.enabled
            && self.codex_shortcut.key == self.recipe_tracker.key
            && self.codex_shortcut.modifiers == self.recipe_tracker.modifiers
    }
}
const PREFERENCES_FORMAT_VERSION: u8 = 1;

impl Default for Preferences {
    fn default() -> Self {
        Self {
            format_version: PREFERENCES_FORMAT_VERSION,
            compass_enabled: true,
            codex_enabled: true,
            codex_shortcut: CodexShortcut::default(),
            wave_enabled: true,
            raid_enabled: true,
            raid_estimate: false,
            wave_stages: WaveStages::default(),
            startup_notification: true,
            check_updates_on_startup: true,
            check_updates_daily: false,
            compass: CompassSettings::default(),
            minimap: MinimapSettings::default(),
            rail_tooltip: RailTooltipSettings::default(),
            countdown_format: Default::default(),
            game_exit: Default::default(),
            recipe_tracker: Default::default(),
        }
    }
}
impl Default for RecipeSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            double_click_pin: true,
            remember_guest_pins: false,
            key: 0x58,
            modifiers: 1,
            position: Self::LEFT_POSITION,
            scale: 100,
        }
    }
}
impl RecipeSettings {
    pub(crate) const LEFT_POSITION: u8 = 3;

    pub fn shortcut_label(self) -> String {
        let mut parts = Vec::new();
        if self.modifiers & 2 != 0 {
            parts.push("Ctrl".to_owned())
        }
        if self.modifiers & 1 != 0 {
            parts.push("Alt".to_owned())
        }
        if self.modifiers & 4 != 0 {
            parts.push("Shift".to_owned())
        }
        parts.push(if self.key >= 0x70 {
            format!("F{}", self.key - 0x70 + 1)
        } else {
            char::from_u32(self.key as u32).unwrap_or('?').to_string()
        });
        parts.join("+")
    }
    pub fn validate(self) -> Result<()> {
        validate_shortcut_key(self.key)?;
        ensure!(
            self.modifiers & !7 == 0 && self.modifiers & 3 != 0,
            "Include Alt or Ctrl in the shortcut."
        );
        ensure!(
            self.position <= Self::LEFT_POSITION && [75, 100, 125, 150].contains(&self.scale),
            "Invalid recipe panel position or scale."
        );
        Ok(())
    }
}
pub fn directory() -> Result<PathBuf> {
    Ok(PathBuf::from(
        std::env::var_os("LOCALAPPDATA").context("Local application-data directory unavailable")?,
    )
    .join("StarRuptureWaveOverlay"))
}
pub fn parse_shortcut(value: &str) -> Result<(u16, u16)> {
    ensure!(value.len() <= 48, "Shortcut is too long. Try Alt+X.");
    let parts: Vec<_> = value.split('+').map(str::trim).collect();
    ensure!(parts.len() >= 2 && parts.len() <= 4, "Enter a shortcut such as Alt+X or Ctrl+Alt+R.");
    let mut modifiers = 0u16;
    for part in &parts[..parts.len() - 1] {
        let flag = match part.to_ascii_lowercase().as_str() {
            "alt" => 1,
            "ctrl" | "control" => 2,
            "shift" => 4,
            _ => anyhow::bail!("Use Alt, Ctrl or Shift in the shortcut."),
        };
        ensure!(modifiers & flag == 0, "Shortcut modifiers must appear once.");
        modifiers |= flag;
    }
    let last = parts.last().unwrap().to_ascii_uppercase();
    let key = if last.len() == 1 && last.as_bytes()[0].is_ascii_alphanumeric() {
        last.as_bytes()[0] as u16
    } else if let Some(number) = last.strip_prefix('F') {
        let n = number.parse::<u16>().context("Choose a letter, number or F1–F11.")?;
        ensure!((1..=11).contains(&n), "Choose F1–F11; F12 is reserved by Windows.");
        0x70 + n - 1
    } else {
        anyhow::bail!("Choose a letter, number or F1–F11.")
    };
    RecipeSettings {
        key,
        modifiers,
        ..RecipeSettings::default()
    }
    .validate()?;
    Ok((key, modifiers))
}
#[derive(Clone, Copy, Debug)]
struct IoStage(&'static str);

const SETTINGS_IN_USE: &str = "The settings file is in use. Try again after closing it.";

impl fmt::Display for IoStage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Failure {
    stage: Option<IoStage>,
    windows_code: Option<i32>,
}

impl Failure {
    pub(crate) fn from_error(error: &anyhow::Error) -> Self {
        Self {
            stage: error.downcast_ref::<IoStage>().copied(),
            windows_code: error
                .downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::raw_os_error),
        }
    }

    pub(crate) fn detail(self, error: &anyhow::Error) -> String {
        let summary = error.to_string();
        let Some(code) = self.windows_code else {
            return summary;
        };
        if self.stage.is_some_and(|stage| stage.0 == SETTINGS_IN_USE) {
            return format!("{summary} (Windows error {code})");
        }

        let system_error = std::io::Error::from_raw_os_error(code).to_string();
        let message = system_error
            .strip_suffix(&format!(" (os error {code})"))
            .unwrap_or(&system_error)
            .trim_end_matches('.');
        if summary == system_error {
            format!("{message} (Windows error {code})")
        } else {
            format!("{summary}\r\n{message} (Windows error {code})")
        }
    }

    pub(crate) fn windows_code(self) -> Option<i32> {
        self.windows_code
    }
}

#[derive(Default)]
pub(crate) struct Diagnostics {
    pub load: Cell<Option<Failure>>,
    pub save: Cell<Option<Failure>>,
}

impl Diagnostics {
    pub(crate) fn append(&self, output: &mut String) {
        let install = if crate::desktop::has_package_identity() {
            "MSIX"
        } else {
            "Unpackaged"
        };
        let _ = write!(output, "\r\nInstallation: {install}");
        for (action, failure) in [("load", self.load.get()), ("save", self.save.get())] {
            if let Some(failure) = failure {
                let _ = write!(output, "\r\nLast settings {action} failure this session");
                if let Some(stage) = failure.stage {
                    let _ = write!(output, ": {stage}");
                }
                if let Some(code) = failure.windows_code() {
                    let _ = write!(output, " (Windows error {code})");
                }
            }
        }
    }
}

pub(crate) fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context(IoStage("Could not open settings")),
    };
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes).context(IoStage("Could not read settings"))?;
    ensure!(bytes.len() <= 4096, "Settings file exceeds its size limit");
    Ok(Some(serde_json::from_slice(&bytes).context(IoStage("Could not decode settings"))?))
}

pub fn load(path: &Path) -> Result<Preferences> {
    let mut preferences: Preferences =
        match read_json(path).context("Could not read preferences")? {
            Some(preferences) => preferences,
            None => {
                let defaults = Preferences::default();
                match write_json_with_flags(path, &defaults, MOVEFILE_WRITE_THROUGH) {
                    Ok(()) => return Ok(defaults),
                    Err(error)
                        if error.downcast_ref::<std::io::Error>().is_some_and(|error| {
                            error.kind() == std::io::ErrorKind::AlreadyExists
                        }) =>
                    {
                        read_json(path)
                            .context("Could not read newly created preferences")?
                            .context("Newly created preferences disappeared")?
                    }
                    Err(error) => return Err(error.context("Could not create default preferences")),
                }
            }
        };
    preferences.minimap.show_zipline_routes = Some(preferences.minimap.zipline_routes_visible());
    preferences.minimap.highlight_ridden_zipline =
        Some(preferences.minimap.ridden_zipline_highlight());
    if let Some(view) = preferences.compass.minimap_view.take() {
        preferences.minimap.view = view;
    }
    preferences.recipe_tracker.validate()?;
    preferences.compass.validate()?;
    preferences.minimap.validate()?;
    preferences.rail_tooltip.validate()?;
    preferences.codex_shortcut.validate()?;
    if preferences.format_version == 0 {
        // Give existing installs the left layout once. The next Settings save
        // writes the format version alongside the player's chosen position.
        preferences.recipe_tracker.position = RecipeSettings::LEFT_POSITION;
        preferences.format_version = PREFERENCES_FORMAT_VERSION;
    }
    Ok(preferences)
}
pub fn save(path: &Path, preferences: Preferences) -> Result<()> {
    preferences.recipe_tracker.validate()?;
    preferences.compass.validate()?;
    preferences.minimap.validate()?;
    preferences.rail_tooltip.validate()?;
    preferences.codex_shortcut.validate()?;
    write_json(path, &preferences)
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    write_json_with_flags(path, value, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)
}

fn check_settings_destination(path: &Path) -> Result<()> {
    let destination = match fs::metadata(path) {
        Ok(destination) => destination,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).context(IoStage("Could not check the settings file")),
    };
    if !destination.is_file() {
        return Err(anyhow::Error::msg(IoStage("The settings location is not a file.")));
    }
    if destination.permissions().readonly() {
        return Err(anyhow::Error::msg(IoStage("The settings file is read-only.")));
    }

    // Ask for rename/delete access without changing the file. Only a sharing violation
    // is conclusive here. The atomic rename still checks permissions and late changes.
    if let Err(error) = OpenOptions::new()
        .access_mode(DELETE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(path)
        && error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32)
    {
        return Err(error).context(IoStage(SETTINGS_IN_USE));
    }
    Ok(())
}

fn write_json_with_flags(path: &Path, value: &impl Serialize, flags: u32) -> Result<()> {
    if flags & MOVEFILE_REPLACE_EXISTING != 0 {
        check_settings_destination(path)?;
    }
    let parent = path.parent().context("Settings directory unavailable")?;
    fs::create_dir_all(parent).context(IoStage("Could not create settings directory"))?;
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .context(IoStage("Could not create temporary settings file"))?;
    let result = (|| -> Result<()> {
        file.write_all(&serde_json::to_vec_pretty(value)?)
            .context(IoStage("Could not write temporary settings file"))?;
        file.sync_all().context(IoStage("Could not flush temporary settings file"))?;
        drop(file);
        let from: Vec<_> = temporary.as_os_str().encode_wide().chain([0]).collect();
        let to: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: Both paths are terminated UTF-16 buffers retained through the call; flags
        // operate only on the owned temporary and explicitly selected destination file.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } == 0 {
            return Err(std::io::Error::last_os_error())
                .context(IoStage("Could not publish preferences"));
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_preferences_and_shortcut_validation() {
        assert_eq!(parse_shortcut("Alt+X").unwrap(), (0x58, 1));
        assert_eq!(parse_shortcut("Ctrl+Alt+F9").unwrap(), (0x78, 3));
        for bad in ["F12", "Alt+F12", "Alt+Alt+X", "Shift+X", "Win+X"] {
            assert!(parse_shortcut(bad).is_err());
        }
        let old: Preferences = serde_json::from_str(r#"{"gameExit":"ask"}"#).unwrap();
        assert_eq!(old.recipe_tracker, RecipeSettings::default());
        assert_eq!(
            old.countdown_format,
            starrupture_observation_model::wave::CountdownFormat::Hours
        );
        assert!(
            RecipeSettings {
                key: 0x7b,
                ..RecipeSettings::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            RecipeSettings {
                modifiers: 0,
                ..RecipeSettings::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            RecipeSettings {
                key: 0x4a,
                modifiers: 3,
                scale: 125,
                position: RecipeSettings::LEFT_POSITION,
                enabled: true,
                double_click_pin: true,
                remember_guest_pins: false,
            }
            .validate()
            .is_ok()
        );
    }
    #[test]
    fn compass_defaults_on_for_existing_preferences_and_can_be_disabled() {
        assert!(serde_json::from_str::<Preferences>("{}").unwrap().compass_enabled);
        let p = Preferences {
            compass_enabled: false,
            ..Preferences::default()
        };
        let bytes = serde_json::to_vec(&p).unwrap();
        assert_eq!(serde_json::from_slice::<Preferences>(&bytes).unwrap(), p);
    }
    #[test]
    fn preferences_round_trip_and_failures_preserve_previous_file() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../local/preferences-tests")
            .join(format!("{}", std::process::id()));
        let path = root.join("preferences.json");
        let fresh = load(&path).unwrap();
        assert_eq!(fresh, Preferences::default());
        assert_eq!(read_json::<Preferences>(&path).unwrap(), Some(fresh));
        assert_eq!(load(&path).unwrap(), fresh);
        assert!(fresh.check_updates_on_startup);
        assert!(!fresh.check_updates_daily);
        assert!(fresh.minimap.enabled);
        assert!(fresh.rail_tooltip.show_endpoint_names);
        assert_eq!(fresh.recipe_tracker.position, RecipeSettings::LEFT_POSITION);

        fs::write(
            &path,
            br#"{"recipeTracker":{"position":2,"scale":125},"minimap":{"enabled":false,"landmarks":[true,true,false,true]}}"#,
        )
        .unwrap();
        let mut upgraded = load(&path).unwrap();
        assert_eq!(upgraded.recipe_tracker.position, RecipeSettings::LEFT_POSITION);
        assert_eq!(upgraded.recipe_tracker.scale, 125);
        assert!(!upgraded.minimap.enabled);
        assert!(!upgraded.minimap.zipline_routes_visible());
        assert!(!upgraded.minimap.ridden_zipline_highlight());
        upgraded.minimap.show_zipline_routes = Some(true);
        upgraded.minimap.highlight_ridden_zipline = Some(true);
        assert!(!upgraded.minimap.landmarks[2] && upgraded.minimap.zipline_routes_visible());
        assert!(upgraded.minimap.ridden_zipline_highlight());
        assert!(upgraded.check_updates_on_startup && upgraded.rail_tooltip.show_endpoint_names);
        upgraded.recipe_tracker.position = 2;
        upgraded.check_updates_on_startup = false;
        upgraded.rail_tooltip.show_endpoint_names = false;
        save(&path, upgraded).unwrap();
        assert_eq!(load(&path).unwrap(), upgraded);

        for game_exit in [GameExit::Ask, GameExit::Exit, GameExit::KeepRunning] {
            let settings = Preferences {
                game_exit,
                ..Preferences::default()
            };
            save(&path, settings).unwrap();
            assert_eq!(load(&path).unwrap(), settings);
        }
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        let original = fs::read(&path).unwrap();
        let original_permissions = fs::metadata(&path).unwrap().permissions();
        let mut permissions = original_permissions.clone();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
        let read_only = save(&path, Preferences::default()).unwrap_err();
        assert_eq!(read_only.to_string(), "The settings file is read-only.");
        assert_eq!(fs::read(&path).unwrap(), original);
        assert!(!temporary.exists());
        fs::set_permissions(&path, original_permissions).unwrap();

        let held = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&path)
            .unwrap();
        let locked = save(&path, Preferences::default()).unwrap_err();
        assert!(locked.to_string().contains("settings file is in use"));
        assert_eq!(
            Failure::from_error(&locked).windows_code(),
            Some(ERROR_SHARING_VIOLATION as i32)
        );
        assert_eq!(fs::read(&path).unwrap(), original);
        assert!(!temporary.exists());
        drop(held);
        save(&path, Preferences::default()).unwrap();
        fs::write(&temporary, b"occupied").unwrap();
        assert!(
            save(
                &path,
                Preferences {
                    game_exit: GameExit::Exit,
                    ..Preferences::default()
                }
            )
            .is_err()
        );
        assert_eq!(load(&path).unwrap(), Preferences::default());
        fs::remove_file(temporary).unwrap();
        let invalid_json = br#"{"gameExit":"invalid"}"#;
        fs::write(&path, invalid_json).unwrap();
        assert!(load(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), invalid_json);
        fs::write(&path, vec![b' '; 4097]).unwrap();
        assert!(load(&path).is_err());
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }
}

#[cfg(test)]
mod feature_preferences_tests {
    use super::*;
    #[test]
    fn legacy_preferences_keep_feature_defaults_and_custom_distances_round_trip() {
        let old: Preferences = serde_json::from_str(r#"{"compassEnabled":false,"countdownFormat":"minutes","gameExit":"ask","recipeTracker":{"enabled":false,"key":74,"modifiers":3,"position":2,"scale":125}}"#).unwrap();
        assert!(!old.compass_enabled);
        assert!(!old.recipe_tracker.enabled);
        assert!(old.wave_enabled);
        assert_eq!(old.wave_stages, WaveStages::default());
        assert_eq!(old.compass, CompassSettings::default());
        assert_eq!(old.rail_tooltip, RailTooltipSettings::default());
        assert!(!old.minimap.hide_fog_of_war);
        let configured = Preferences {
            wave_enabled: false,
            wave_stages: WaveStages {
                stable: false,
                cooling: false,
                ..old.wave_stages
            },
            compass: CompassSettings {
                minimap_view: None,
                wait_for_map: false,
                arrival_enabled: false,
                arrival_metres: 50,
                departure_metres: 65,
            },
            minimap: MinimapSettings {
                enabled: true,
                view: MinimapView::HeadingUp,
                size: MinimapSize::Large,
                transparency: 35,
                hide_fog_of_war: true,
                landmarks: [true, false, true, false],
                show_zipline_routes: Some(true),
                highlight_ridden_zipline: Some(false),
                underground_caves: false,
            },
            rail_tooltip: RailTooltipSettings {
                enabled: false,
                aim_delay_ms: 650,
                size: RailTooltipSize::Large,
                show_diagnostics: false,
                show_endpoint_names: true,
            },
            ..old
        };
        let bytes = serde_json::to_vec(&configured).unwrap();
        assert_eq!(serde_json::from_slice::<Preferences>(&bytes).unwrap(), configured);
    }
    #[test]
    fn timer_stages_filter_hud_labels_independently() {
        let stage_labels =
            ["STABLE", "PRE-WAVE", "APPROACHING", "INCINERATING", "COOLING", "GROWBACK", "FADEOUT"];
        for (setting, stage) in
            ["stable", "preWave", "approaching", "incinerating", "cooling", "growback", "fadeout"]
                .into_iter()
                .zip(stage_labels)
        {
            let stages: WaveStages =
                serde_json::from_value(serde_json::json!({ (setting): false })).unwrap();
            for label in stage_labels {
                assert_eq!(stages.shows(label), label != stage, "{setting} toggled {label}");
            }
        }
        assert!(!WaveStages::default().shows("UNAVAILABLE"));
    }
    #[test]
    fn compass_can_wait_for_positive_map_unlock_evidence() {
        let after_unlock = CompassSettings::default();
        let from_start = CompassSettings {
            wait_for_map: false,
            ..after_unlock
        };
        for state in [None, Some(false), Some(true)] {
            assert!(from_start.allows_map_state(state));
            assert_eq!(after_unlock.allows_map_state(state), state == Some(true));
        }
    }

    #[test]
    fn arrival_configuration_rejects_ambiguous_or_unbounded_thresholds() {
        for (arrival_metres, departure_metres) in
            [(0, 35), (25, 25), (35, 25), (1001, 1200), (1000, 1501)]
        {
            assert!(
                CompassSettings {
                    arrival_metres,
                    departure_metres,
                    ..Default::default()
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            CompassSettings {
                arrival_metres: 1000,
                departure_metres: 1500,
                ..Default::default()
            }
            .validate()
            .is_ok()
        );
    }
}
