//! Native hover help shared by Settings labels and controls.
use super::{SETTINGS_CLOSE, State};
use crate::desktop::panel;
use std::{
    mem::size_of,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::ScreenToClient,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::*, HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::IsWindowEnabled,
            WindowsAndMessaging::*,
        },
    },
    w,
};

pub(super) const DESCRIPTIONS: &[(&[i32], *const u16)] = &[
    (
        &[110],
        w!(
            "Start the overlay when you sign in to Windows. It waits in the tray until StarRupture starts."
        ),
    ),
    (&[191], w!("Show a tray notification when you start the overlay yourself.")),
    (
        &[162, 111],
        w!(
            "Choose whether the overlay stays in the tray, asks what to do or exits when StarRupture closes."
        ),
    ),
    (
        &[164, 112, 113],
        w!(
            "Manage the desktop shortcut that opens the overlay and starts StarRupture through Steam. Changes apply immediately."
        ),
    ),
    (&[236, 235], w!("The version of the overlay you’re running.")),
    (
        &[237],
        w!(
            "Check once at launch and show a tray notification if a newer stable version is available."
        ),
    ),
    (
        &[238],
        w!(
            "Check every 24 hours while the overlay is running and show a tray notification if a newer stable version is available."
        ),
    ),
    (&[232], w!("Check Microsoft Store for the Store version, or GitHub for the portable build.")),
    (&[233], w!("Open the newer version’s release notes in your browser.")),
    (
        &[180],
        w!(
            "Show the current rupture stage and how much time remains. The countdown pauses with the game."
        ),
    ),
    (
        &[170, 156],
        w!(
            "Choose whether long countdowns show hours or total minutes. This also applies to the Base attack timer estimate."
        ),
    ),
    (
        &[194],
        w!(
            "Choose which rupture stages display the Wave Timer. It continues tracking through hidden stages."
        ),
    ),
    (&[195], w!("Select or clear all rupture stages at once.")),
    (&[196], w!("The world is stable. The timer counts down to the next rupture.")),
    (&[197], w!("The final warning before the rupture begins.")),
    (&[198], w!("The rupture wave is underway and approaching.")),
    (&[199], w!("The first seven seconds of the heat phase.")),
    (&[200], w!("The rest of the heat phase, before the world starts to recover.")),
    (&[201], w!("The world is recovering after the wave, before conditions stabilise.")),
    (
        &[202],
        w!(
            "The overlay detects the rupture’s heat phase but can’t tell whether it’s incinerating or cooling."
        ),
    ),
    (
        &[225],
        w!(
            "Show charge and attack status after you upgrade a Base Core for the first time in this world. This row can appear on its own when the Wave Timer is hidden."
        ),
    ),
    (
        &[226],
        w!(
            "Show the estimated game time until a nearby Monolith reaches full charge. The attack can start once you’re in range."
        ),
    ),
    (
        &[187],
        w!(
            "Open the in-game Codex to look up recipes, buildings, equipment and corporation rewards."
        ),
    ),
    (&[188, 189], w!("Choose the key or combination that opens the Codex during gameplay.")),
    (
        &[150],
        w!("Show up to three pinned sets of recipe, upgrade or corporation delivery requirements."),
    ),
    (&[172], w!("Choose how to pin and unpin items at the Recipe Station.")),
    (
        &[166, 151],
        w!(
            "Pin or unpin the recipe under the cursor at the Recipe Station. Use the shortcut outside the station to clear the pins."
        ),
    ),
    (
        &[157],
        w!(
            "Double-click a recipe at the Recipe Station to pin it. Double-click it again to unpin it."
        ),
    ),
    (
        &[super::REMEMBER_GUEST_PINS],
        w!("Restore the same pinned requirements whenever you join a game as a guest."),
    ),
    (&[173], w!("Adjust where the pin panels appear and how large they are.")),
    (&[167, 152], w!("Place pins on the right, or choose Left to place them above the minimap.")),
    (
        &[168, 153],
        w!(
            "Adjust the pin size. On the left, this also sets the width of the minimap and automatically placed timer."
        ),
    ),
    (&[216], w!("Show what a logistics rail provides or expects when you aim at it.")),
    (
        &[217, 218],
        w!(
            "How long to hold your aim on a rail before the overlay traces it. Enter 150–750 milliseconds."
        ),
    ),
    (&[219, 220], w!("Change the size of the rail tooltip and its text.")),
    (
        &[221],
        w!(
            "Show messages for disconnected rails, missing items, conflicting item types and trace errors."
        ),
    ),
    (
        &[224],
        w!(
            "Show the buildings at both ends of the rail. Custom names appear when set, and branching rails can list several destinations."
        ),
    ),
    (&[174], w!("Show your heading and the direction and distance to your Personal Marker.")),
    (&[192, 193], w!("Choose whether the compass appears before you unlock the in-game map.")),
    (
        &[175, 181],
        w!("Show a cue when you come within the arrival distance of your Personal Marker."),
    ),
    (&[182, 183], w!("Distance from your Personal Marker at which the arrival cue appears.")),
    (
        &[184, 185],
        w!(
            "Distance at which the arrival cue clears. Use a larger value than the arrival distance to avoid flicker."
        ),
    ),
    (&[205], w!("Show a minimap after you unlock the in-game map.")),
    (
        &[203, 204],
        w!(
            "North up keeps the terrain fixed. Heading up rotates it with your character’s heading."
        ),
    ),
    (
        &[206, 207],
        w!(
            "Choose the minimap size. When pins are on the left, the map follows the Left HUD scale instead."
        ),
    ),
    (
        &[214, 215],
        w!("Set how transparent the minimap is. At 0% it is opaque. At 100% it is invisible."),
    ),
    (
        &[223],
        w!("Reveal terrain you haven’t explored yet. Your Personal Marker is visible either way."),
    ),
    (
        &[208],
        w!("Choose which nearby landmarks appear on the minimap and its legend once unlocked."),
    ),
    (&[209], w!("Show the nearest Habitat and how far away it is.")),
    (&[210], w!("Show the nearest Base Core and how far away it is.")),
    (
        &[211],
        w!(
            "Show the nearest zipline. While riding, the minimap shows the route ahead and behind you."
        ),
    ),
    (&[212], w!("Show the nearest Teleporter and how far away it is.")),
    (&[IDCANCEL, SETTINGS_CLOSE], w!("Close Settings and discard unsaved changes.")),
    (&[IDOK], w!("Apply and save your changes.")),
];

pub(super) fn create(state: &State) -> HWND {
    let window = state.window.get();
    // SAFETY: This popup is owned by Settings. Its class name has static storage, and
    // registered text remains valid for the lifetime of both the dialog and popup.
    unsafe {
        let popup = CreateWindowExW(
            WS_EX_TOPMOST,
            TOOLTIPS_CLASSW,
            null(),
            WS_POPUP | TTS_NOPREFIX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            window,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if popup.is_null() {
            return popup;
        }
        SendMessageW(
            popup,
            TTM_SETMAXTIPWIDTH,
            0,
            (310 * GetDpiForWindow(window).max(96) / 96) as isize,
        );
        for &(ids, description) in DESCRIPTIONS {
            for &id in ids {
                let control = GetDlgItem(window, id);
                if !control.is_null() {
                    let tool = TTTOOLINFOW {
                        cbSize: size_of::<TTTOOLINFOW>() as u32,
                        uFlags: TTF_IDISHWND | TTF_SUBCLASS,
                        hwnd: window,
                        uId: control as usize,
                        lpszText: description.cast_mut(),
                        ..Default::default()
                    };
                    SendMessageW(popup, TTM_ADDTOOLW, 0, (&raw const tool) as isize);
                }
            }
        }
        popup
    }
}

pub(super) fn theme(state: &State) {
    let popup = state.settings_tooltips.get();
    if popup.is_null() {
        return;
    }
    let dark = state.settings_style.as_ref().is_some_and(|style| style.is_dark());
    // SAFETY: The popup and retained dialog font belong to Settings. Colours are scalars.
    unsafe {
        let theme = if dark {
            w!("")
        } else {
            null()
        };
        SetWindowTheme(popup, theme, theme);
        if dark {
            SendMessageW(popup, TTM_SETTIPBKCOLOR, panel::FRAME as usize, 0);
            SendMessageW(popup, TTM_SETTIPTEXTCOLOR, panel::INK as usize, 0);
        }
        SendMessageW(popup, WM_SETFONT, state.settings_font.get() as usize, 1);
    }
}

pub(super) fn refresh_disabled(state: &State) {
    let window = state.window.get();
    let popup = state.settings_tooltips.get();
    if popup.is_null() {
        return;
    }
    // SAFETY: All HWNDs belong to the dialog. Windows reads each initialized tool rectangle
    // synchronously. Text has static storage. Disabled children route mouse input to the parent,
    // so their visible rectangles need dialog-owned tools alongside the normal HWND tools.
    unsafe {
        SendMessageW(popup, TTM_POP, 0, 0);
        for &(ids, description) in DESCRIPTIONS {
            for &id in ids {
                let mut tool = TTTOOLINFOW {
                    cbSize: size_of::<TTTOOLINFOW>() as u32,
                    uFlags: TTF_SUBCLASS,
                    hwnd: window,
                    uId: id as usize,
                    lpszText: description.cast_mut(),
                    ..Default::default()
                };
                SendMessageW(popup, TTM_DELTOOLW, 0, (&raw const tool) as isize);
                let control = GetDlgItem(window, id);
                if control.is_null()
                    || IsWindowEnabled(control) != 0
                    || GetWindowLongW(control, GWL_STYLE) as u32 & WS_VISIBLE == 0
                {
                    continue;
                }
                let mut bounds = RECT::default();
                if GetWindowRect(control, &mut bounds) == 0 {
                    continue;
                }
                let mut start = POINT {
                    x: bounds.left,
                    y: bounds.top,
                };
                let mut end = POINT {
                    x: bounds.right,
                    y: bounds.bottom,
                };
                ScreenToClient(window, &mut start);
                ScreenToClient(window, &mut end);
                tool.rect = RECT {
                    left: start.x,
                    top: start.y,
                    right: end.x,
                    bottom: end.y,
                };
                SendMessageW(popup, TTM_ADDTOOLW, 0, (&raw const tool) as isize);
            }
        }
    }
}
