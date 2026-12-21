//! User-requested support reports. Only fixed messages and build identifiers cross this boundary.
use super::{App, HWND, now_ms, waves_stopped, wide};
use crate::connection::GameStatus;
use anyhow::{Result, ensure};
use starrupture_observation_model::overlay_stream::RaidReading;
use starrupture_overlay_reader::overlay_stream::{SessionDetails, SessionRole};
use std::{ffi::OsString, fmt::Write, os::windows::ffi::OsStringExt, path::PathBuf};
use windows_sys::Win32::UI::{
    Controls::Dialogs::{
        CommDlgExtendedError, GetSaveFileNameW, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    },
    WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_YESNO, MessageBoxW,
    },
};

#[derive(Clone, Copy)]
pub(super) struct PanelStatus {
    session: u64,
    settings: crate::preferences::Preferences,
    panels: [&'static str; 7],
}

pub(super) fn remember(app: &mut App) {
    let Ok(reading) = app.shared.try_lock() else {
        return;
    };
    if app.hidden
        || app.pause_position
        || reading.no_world
        || !reading.gameplay_ready
        || !reading.connection.connected
        || reading.menu.is_some_and(|(open, _)| open)
    {
        return;
    }
    let settings = app.dialog_context.preferences.get();
    let details = details(&reading.connection.status);
    let status = panel_status(app, &reading, settings, details);
    let session = reading.minimap_session;
    drop(reading);
    app.panel_status = Some(PanelStatus {
        session,
        settings,
        panels: add_on_demand_panels(app, status),
    });
}

fn details(status: &GameStatus) -> SessionDetails {
    match status {
        GameStatus::Running {
            details,
            ..
        } => *details,
        _ => SessionDetails::default(),
    }
}

fn add_on_demand_panels(
    app: &App,
    [wave, attack, compass, minimap]: [&'static str; 4],
) -> [&'static str; 7] {
    let (codex, rail) = app.codex.diagnostics();
    [wave, attack, compass, minimap, codex, app.recipe.diagnostic_status(), rail]
}

fn panel_status(
    app: &App,
    reading: &super::Reading,
    settings: crate::preferences::Preferences,
    details: SessionDetails,
) -> [&'static str; 4] {
    let now = now_ms().max(0) as u64;
    let wave = if app.countdown_eligible {
        "Panel shown"
    } else if details.wave_layout == Some(false) {
        "Could not validate the wave timer and environmental wave subsystems"
    } else if reading.value.is_none() {
        "No validated wave observation for this session"
    } else if waves_stopped(reading.value.as_deref(), now, 5000) {
        "Waves stopped or the last wave reading expired"
    } else if !settings.wave_stages.shows(app.frame.stage) {
        "Current rupture stage is hidden in Settings or unavailable"
    } else {
        "Panel could not be displayed"
    };

    let attack = if app.raid.is_some() {
        "Panel shown"
    } else {
        match reading.raid_reading {
            Some(RaidReading::FirstUpgradeRequired) => "First Base Core upgrade required",
            Some(RaidReading::ReadFailed) => "Could not validate Core progression or Monolith data",
            Some(RaidReading::NoEstimate) => "No current Monolith status",
            Some(RaidReading::Sample(_)) => {
                "The last Monolith reading expired or could not be displayed"
            }
            None => "Waiting for the first Base attack timer reading",
        }
    };
    let sample = reading.compass.as_ref();
    let map_sample = reading.minimap_sample.as_ref().or(sample);
    let compass = if app.compass.diagnostic_visible() {
        "Panel shown"
    } else if let Some(sample) = sample {
        if settings.compass.allows_map_state(sample.map_unlocked) {
            "Waiting for a fresh compass reading"
        } else if sample.map_unlocked == Some(false) {
            "Waiting for the in-game map unlock"
        } else {
            "Could not confirm the map unlock"
        }
    } else {
        "No navigation reading yet"
    };
    let minimap = if app.compass.diagnostic_minimap_visible() {
        "Panel shown"
    } else if let Some(sample) = map_sample {
        match sample.map_unlocked {
            Some(false) => "Waiting for the in-game map unlock",
            None => "Could not confirm the map unlock",
            Some(true) if sample.map_position.is_none() => {
                "Could not read the player's map position"
            }
            Some(true) if sample.terrain_layer.is_none() => {
                "Could not read the terrain layer for this world"
            }
            Some(true) if !settings.minimap.hide_fog_of_war && sample.fog.is_none() => {
                "Waiting for fog-of-war data"
            }
            Some(true)
                if settings.minimap.view == crate::preferences::MinimapView::HeadingUp
                    && sample.map_heading.is_none() =>
            {
                "Waiting for a first-person heading"
            }
            Some(true) => app.compass.diagnostic_minimap_rendering(),
        }
    } else {
        "No minimap observation yet"
    };
    [wave, attack, compass, minimap]
}

pub(super) fn available(app: &App, reading: &super::Reading) -> bool {
    snapshot(app, reading).is_some()
}

fn snapshot(app: &App, reading: &super::Reading) -> Option<PanelStatus> {
    app.panel_status.filter(|status| {
        reading.gameplay_ready
            && !reading.no_world
            && reading.connection.connected
            && status.session == reading.minimap_session
            && status.settings == app.dialog_context.preferences.get()
    })
}

pub(super) fn report(app: &App) -> Option<String> {
    let settings = app.dialog_context.preferences.get();
    let reading = app.shared.lock().unwrap_or_else(|error| error.into_inner());
    let details = details(&reading.connection.status);
    let states = snapshot(app, &reading)?.panels;
    let game = match details.game_build {
        Some(130045) => "0.4.0 (build 130045)".into(),
        Some(131596) => "0.4.1 (build 131596)".into(),
        Some(build) => format!("Build {build}"),
        None => "Unavailable".into(),
    };
    let role = match details.role {
        SessionRole::Host => "Host",
        SessionRole::Guest => "Guest",
        SessionRole::SinglePlayer => "Single-player",
        SessionRole::Unknown => "Unknown",
    };
    let connection = reading.connection.label();
    drop(reading);
    let panels = [
        ("Wave Timer", settings.wave_enabled),
        ("Base attack timer", settings.raid_enabled),
        ("Compass", settings.compass_enabled),
        ("Minimap", settings.minimap.enabled),
        ("Codex", settings.codex_enabled),
        ("Pinned requirements", settings.recipe_tracker.enabled),
        ("Rail tooltip", settings.rail_tooltip.enabled),
    ];
    let mut report = format!(
        "StarRupture Overlay diagnostics\r\n\r\nOverlay version: {}\r\nOverlay revision: {}\r\nGame version: {game}\r\nSession role: {role}\r\nConnection: {connection}",
        env!("OVERLAY_APP_VERSION"),
        env!("OVERLAY_REVISION"),
    );
    app.dialog_context.preferences_diagnostics.append(&mut report);
    report.push_str("\r\n\r\nEnabled features\r\n");
    let mut any = false;
    for ((panel, enabled), state) in panels.into_iter().zip(states) {
        if enabled {
            any = true;
            let _ = write!(report, "{panel}: {state}\r\n");
        }
    }
    if !any {
        report.push_str("No overlay features enabled.\r\n");
    }
    Some(report)
}

pub(super) fn save(owner: HWND, report: &str) {
    let result = (|| -> Result<Option<PathBuf>> {
        let mut path = [0u16; 1024];
        let filename = wide("StarRupture-Overlay-Diagnostics.txt");
        path[..filename.len()].copy_from_slice(&filename);
        let filter = wide("Text files (*.txt)\0*.txt\0");
        let title = wide("Save StarRupture Overlay diagnostics");
        let extension = wide("txt");
        let mut dialog = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: owner,
            lpstrFilter: filter.as_ptr(),
            lpstrFile: path.as_mut_ptr(),
            nMaxFile: path.len() as u32,
            lpstrTitle: title.as_ptr(),
            lpstrDefExt: extension.as_ptr(),
            Flags: OFN_NOCHANGEDIR | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST,
            ..Default::default()
        };
        // SAFETY: The owned path buffer and the terminated strings remain live for the dialog.
        if unsafe { GetSaveFileNameW(&mut dialog) } == 0 {
            // SAFETY: The extended-error API reads thread-local common-dialog state.
            ensure!(unsafe { CommDlgExtendedError() } == 0, "Save dialog failed");
            return Ok(None);
        }
        let end = path.iter().position(|&unit| unit == 0).unwrap_or(path.len());
        let selected = PathBuf::from(OsString::from_wide(&path[..end]));
        std::fs::write(&selected, report)?;
        Ok(Some(selected))
    })();
    match result {
        Ok(None) => {}
        Ok(Some(path)) => {
            if message(
                owner,
                "Diagnostics saved. Open the report now?",
                MB_YESNO | MB_ICONINFORMATION | MB_DEFBUTTON2,
            ) == IDYES
                && crate::desktop::open(owner, &path).is_err()
            {
                message(
                    owner,
                    "Diagnostics were saved, but Windows could not open the report.",
                    MB_OK | MB_ICONERROR,
                );
            }
        }
        Err(_) => {
            message(
                owner,
                "Could not save the diagnostics report. Try a different location.",
                MB_OK | MB_ICONERROR,
            );
        }
    }
}

fn message(owner: HWND, text: &str, flags: u32) -> i32 {
    // SAFETY: The dialog borrows its owner and both terminated strings only for this call.
    unsafe { MessageBoxW(owner, wide(text).as_ptr(), wide("StarRupture Overlay").as_ptr(), flags) }
}
