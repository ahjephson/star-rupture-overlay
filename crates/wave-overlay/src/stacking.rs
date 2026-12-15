//! Keep our ordinary top-level HUD immediately above the game, below windows
//! that cover the game. No foreign ownership, activation, injection or game changes.
use std::ptr::null_mut;
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::IntersectRect, UI::WindowsAndMessaging::*};

pub(super) const EXTENDED_STYLE: u32 =
    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED;
const POSITION_FLAGS: u32 = SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOMOVE | SWP_NOSIZE;

/// Changes only our HWND. Topmost games are followed only while foreground;
/// switching away hides and demotes the HUD without activating another window.
pub(super) fn follow_game(overlay: HWND, game: HWND) -> bool {
    // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
    // identity themselves, and neither dereference Rust memory nor transfer ownership.
    follow_game_with_foreground(overlay, game, || unsafe { GetForegroundWindow() })
}

// A foreground provider lets the owned-window diagnostic exercise focus transitions
// without stealing the user's actual foreground window.

pub(super) fn follow_game_with_foreground(
    overlay: HWND,
    game: HWND,
    foreground: impl Fn() -> HWND,
) -> bool {
    follow(overlay, game, game, foreground)
}

/// Keep persistent HUD above the visible Codex backdrop when there is one.
pub(super) fn follow_hud(overlay: HWND, game: HWND, backdrop: HWND) -> bool {
    if backdrop.is_null() {
        follow_game(overlay, game)
    } else {
        follow_companion(overlay, backdrop, game)
    }
}

/// Place a close target or another companion above its own panel.
pub(super) fn follow_companion(overlay: HWND, anchor: HWND, game: HWND) -> bool {
    // SAFETY: A foreground query borrows the returned handle without taking ownership.
    follow(overlay, anchor, game, || unsafe { GetForegroundWindow() })
}

/// Temporarily hide a promoted Codex when neither it nor the game has focus.
pub(super) fn suspend_topmost_codex(codex: HWND, backdrop: HWND) {
    // SAFETY: Both HWNDs belong to the Codex on this UI thread.
    unsafe {
        if topmost(codex) || topmost(backdrop) {
            hide_and_demote(codex);
            hide_and_demote(backdrop);
        }
    }
}

fn follow(overlay: HWND, anchor: HWND, game: HWND, foreground: impl Fn() -> HWND) -> bool {
    // SAFETY: Only the overlay HWND is moved or hidden. Game and anchor HWNDs are borrowed
    // for native queries and no pointers are retained across message dispatch.
    unsafe {
        if IsWindow(overlay) == 0 || overlay == game || overlay == anchor {
            return false;
        }
        if !target_available(game) || !target_available(anchor) {
            hide_and_demote(overlay);
            return false;
        }
        let game_topmost = topmost(game);
        if topmost(anchor) != game_topmost || (game_topmost && foreground() != game) {
            hide_and_demote(overlay);
            return false;
        }
        if !game_topmost
            && topmost(overlay)
            && SetWindowPos(overlay, HWND_NOTOPMOST, 0, 0, 0, 0, POSITION_FLAGS) == 0
        {
            hide_and_demote(overlay);
            return false;
        }

        // A modal backdrop stays directly above the game. HUD peers and companions can
        // keep their existing order within the same uninterrupted group.
        let allow_peers = anchor != game || extended_style(overlay) & WS_EX_TRANSPARENT != 0;
        let in_place =
            || topmost(overlay) == game_topmost && above_hud_group(overlay, anchor, allow_peers);
        if !in_place() {
            let previous = GetWindow(anchor, GW_HWNDPREV);
            let after = if previous.is_null()
                || previous == overlay
                || (!game_topmost && topmost(previous))
            {
                if game_topmost {
                    HWND_TOPMOST
                } else {
                    HWND_TOP
                }
            } else {
                previous
            };
            if SetWindowPos(overlay, after, 0, 0, 0, 0, POSITION_FLAGS) == 0 {
                hide_and_demote(overlay);
                return false;
            }
        }

        let valid = || {
            target_available(game)
                && target_available(anchor)
                && topmost(game) == game_topmost
                && topmost(anchor) == game_topmost
                && (!game_topmost || foreground() == game)
                && in_place()
        };
        if !valid() {
            hide_and_demote(overlay);
            return false;
        }
        if IsWindowVisible(overlay) != 0 {
            return true;
        }

        // Reveal the retained surface only after ordering and focus are verified.
        if SetWindowPos(
            overlay,
            null_mut(),
            0,
            0,
            0,
            0,
            POSITION_FLAGS | SWP_NOZORDER | SWP_SHOWWINDOW,
        ) == 0
            || !valid()
        {
            hide_and_demote(overlay);
            return false;
        }
        true
    }
}

/// Restore the visible game HUD together after Windows raises an ordinary foreground game.
pub(super) fn restore_visible_hud(root: HWND, game: HWND) {
    // SAFETY: Both handles are borrowed for a scalar foreground comparison.
    if unsafe { GetForegroundWindow() } == game {
        restore_group(root, game);
    }
}

fn restore_group(root: HWND, game: HWND) {
    // SAFETY: Only visible HUD windows owned by the root's UI thread are repositioned.
    // The game and predecessor are borrowed for native ordering queries.
    unsafe {
        if !target_available(game) || topmost(game) {
            return;
        }
        let owner = GetWindowThreadProcessId(root, null_mut());
        let mut windows = Vec::new();
        let mut current = GetWindow(game, GW_HWNDNEXT);
        for _ in 0..256 {
            if current.is_null() {
                break;
            }
            if IsWindowVisible(current) != 0 && (current == root || is_hud_peer(current, owner)) {
                windows.push(current);
            }
            current = GetWindow(current, GW_HWNDNEXT);
        }
        if windows.is_empty() {
            return;
        }
        let mut after = GetWindow(game, GW_HWNDPREV);
        if after.is_null() || topmost(after) {
            after = HWND_TOP;
        }
        let mut batch = BeginDeferWindowPos(windows.len() as i32);
        for window in windows {
            if batch.is_null() {
                return;
            }
            batch = DeferWindowPos(batch, window, after, 0, 0, 0, 0, POSITION_FLAGS);
            after = window;
        }
        if !batch.is_null() {
            EndDeferWindowPos(batch);
        }
    }
}

fn is_hud_peer(window: HWND, owner: u32) -> bool {
    // SAFETY: Win32 validates borrowed handles. The class-name buffer is stack-owned.
    unsafe {
        if window.is_null() || owner == 0 || GetWindowThreadProcessId(window, null_mut()) != owner {
            return false;
        }
        let style = extended_style(window);
        let common_style = EXTENDED_STYLE & !WS_EX_TRANSPARENT;
        if style & common_style != common_style {
            return false;
        }
        if style & WS_EX_TRANSPARENT != 0 {
            return true;
        }
        let mut class = [0u16; 48];
        let length = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32);
        length > 0
            && [
                "StarRuptureRecipeClose",
                crate::recipe_tracker::ITEM_LINK_CLASS,
                crate::compass::ZOOM_CONTROL_CLASS,
            ]
            .iter()
            .any(|name| class[..length as usize].iter().copied().eq(name.encode_utf16()))
    }
}

/// The caller supplies borrowed windows on the HUD's UI thread.
unsafe fn above_hud_group(overlay: HWND, anchor: HWND, allow_peers: bool) -> bool {
    // SAFETY: Win32 verifies borrowed handles. The class-name buffer is stack-owned.
    unsafe {
        let mut current = GetWindow(anchor, GW_HWNDPREV);
        if current == overlay {
            return true;
        }
        if !allow_peers {
            return false;
        }
        let owner = GetWindowThreadProcessId(overlay, null_mut());
        for _ in 0..32 {
            if !is_hud_peer(current, owner) {
                return false;
            }
            current = GetWindow(current, GW_HWNDPREV);
            if current == overlay {
                return true;
            }
        }
        false
    }
}

/// # Safety
/// Call on the overlay UI thread with a borrowed native HWND; Win32 may reject stale handles
/// and no ownership is transferred.
unsafe fn topmost(window: HWND) -> bool {
    // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
    // identity themselves, and neither dereference Rust memory nor transfer ownership.
    extended_style(window) & WS_EX_TOPMOST != 0
}

fn extended_style(window: HWND) -> u32 {
    // SAFETY: Win32 queries a scalar style for the lifetime of the borrowed handle.
    unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 }
}

/// # Safety
/// overlay must belong to this UI-thread owner; it must never be a game or unrelated
/// application window.
unsafe fn hide_and_demote(overlay: HWND) {
    // SAFETY: The UI thread uses owned overlay/menu HWNDs and borrowed comparison handles; native
    // position/style values are scalar, and referenced menu/state objects remain alive through
    // synchronous dispatch.
    unsafe {
        ShowWindow(overlay, SW_HIDE);
        if topmost(overlay) {
            SetWindowPos(overlay, HWND_NOTOPMOST, 0, 0, 0, 0, POSITION_FLAGS);
        }
    }
}

/// # Safety
/// Pass only a borrowed native HWND for validation; this query must not be interpreted as
/// retaining or owning the target.
unsafe fn target_available(game: HWND) -> bool {
    // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
    // identity themselves, and neither dereference Rust memory nor transfer ownership.
    unsafe {
        !game.is_null() && IsWindow(game) != 0 && IsWindowVisible(game) != 0 && IsIconic(game) == 0
    }
}

/// Uses owned, off-screen test windows only: never moves/focuses an actual app,
/// accesses the game or launches a second HUD. Exercises real Win32 ordering.
pub(super) fn self_test() -> Result<(), Box<dyn std::error::Error>> {
    use serde_json::json;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain([0]).collect()
    }
    struct OwnedWindow(HWND);
    impl OwnedWindow {
        fn close(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Only this UI/fixture owner destroys its HWND; boxed callback state
                // remains alive until DestroyWindow completes, and stale handles are validated by
                // Win32.
                unsafe {
                    DestroyWindow(self.0);
                }
                self.0 = null_mut();
            }
        }
    }
    impl Drop for OwnedWindow {
        fn drop(&mut self) {
            self.close();
        }
    }
    /// # Safety
    /// Call only with Win32 message parameters for this owned fixture class; no Rust
    /// creation-state pointer is installed for this default-procedure wrapper.
    unsafe extern "system" fn procedure(window: HWND, message: u32, w: usize, l: isize) -> isize {
        if message == WM_MOUSEACTIVATE {
            MA_NOACTIVATE as isize
        } else {
            // SAFETY: This callback forwards the original Win32 message parameters unchanged;
            // message-owned pointers remain valid for the synchronous default handling.
            unsafe { DefWindowProcW(window, message, w, l) }
        }
    }
    fn require(value: bool, label: &str) -> Result<(), Box<dyn std::error::Error>> {
        if value {
            Ok(())
        } else {
            Err(format!("Stacking check failed: {label}").into())
        }
    }
    /// # Safety
    /// Both arguments must be native HWNDs borrowed by this fixture; ordering is only
    /// observed and neither target is retained.
    unsafe fn above(first: HWND, second: HWND) -> bool {
        // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native handle
        // identity themselves, and neither dereference Rust memory nor transfer ownership.
        let mut current = unsafe { GetWindow(second, GW_HWNDPREV) };
        // Bounded because windows can disappear/reorder during enumeration.
        for _ in 0..4096 {
            if current.is_null() {
                return false;
            }
            if current == first {
                return true;
            }
            // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native
            // handle identity themselves, and neither dereference Rust memory nor transfer
            // ownership.
            current = unsafe { GetWindow(current, GW_HWNDPREV) };
        }
        false
    }
    // SAFETY: The registered callback has the Win32 ABI, class/title strings remain live during
    // creation, and any creation-state box stays at a stable address until after the new HWND is
    // destroyed.
    unsafe {
        let foreground = GetForegroundWindow();
        let module = GetModuleHandleW(null_mut());
        let class = wide("StarRuptureStackingSelfTest");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: module,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        require(RegisterClassW(&wc) != 0, "register fixture class")?;
        let create =
            |x, y, width, height, style| -> Result<OwnedWindow, Box<dyn std::error::Error>> {
                let window = CreateWindowExW(
                    style,
                    class.as_ptr(),
                    wide("Offscreen stacking fixture").as_ptr(),
                    WS_POPUP,
                    x,
                    y,
                    width,
                    height,
                    null_mut(),
                    null_mut(),
                    module,
                    null_mut(),
                );
                require(!window.is_null(), "create fixture")?;
                Ok(OwnedWindow(window))
            };
        let normal = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let mut game = create(-30000, -30000, 1000, 800, normal)?;
        let hud = create(-29992, -29992, 220, 84, EXTENDED_STYLE)?;
        let hud_peer = create(-29750, -29992, 100, 84, EXTENDED_STYLE)?;
        let browser = create(-29000, -30000, 1000, 800, normal)?;
        let cover = create(-30000, -30000, 1000, 800, normal)?;
        let raise = |window, after| {
            SetWindowPos(window, after, 0, 0, 0, 0, POSITION_FLAGS | SWP_SHOWWINDOW) != 0
        };
        require(raise(game.0, HWND_TOP), "show fixture game")?;
        require(
            !follow_game(game.0, game.0) && IsWindowVisible(game.0) != 0,
            "invalid same-window request leaves target unchanged",
        )?;
        require(follow_game(hud.0, game.0), "HUD above game")?;
        require(
            raise(hud_peer.0, hud.0) && follow_game(hud_peer.0, game.0),
            "second HUD above game",
        )?;
        require(GetWindow(game.0, GW_HWNDPREV) == hud_peer.0, "new HUD joins game edge")?;
        for _ in 0..100 {
            require(
                follow_game(hud.0, game.0)
                    && follow_game(hud_peer.0, game.0)
                    && GetWindow(game.0, GW_HWNDPREV) == hud_peer.0
                    && GetWindow(hud_peer.0, GW_HWNDPREV) == hud.0,
                "HUD peers keep stable order across refreshes",
            )?;
        }
        require(
            raise(cover.0, hud.0)
                && GetWindow(hud_peer.0, GW_HWNDPREV) == cover.0
                && follow_game(hud.0, game.0)
                && above(cover.0, hud.0),
            "unrelated windows still split HUD groups",
        )?;
        require(
            raise(game.0, HWND_TOP) && above(game.0, hud.0),
            "game activation raises its window",
        )?;
        let peer_was_above = above(hud_peer.0, hud.0);
        restore_group(hud.0, game.0);
        require(
            above(hud_peer.0, hud.0) == peer_was_above
                && above(hud_peer.0, game.0)
                && above(hud.0, game.0)
                && above(game.0, cover.0),
            "foreground restore moves visible HUD peers together",
        )?;
        require(
            raise(game.0, hud_peer.0) && above(game.0, hud.0) && above(hud_peer.0, game.0),
            "later activation reorder only covers the lower HUD",
        )?;
        restore_group(hud.0, game.0);
        require(
            above(hud_peer.0, hud.0) && above(hud.0, game.0),
            "settling window restores the HUD covered by a second reorder",
        )?;
        ShowWindow(hud_peer.0, SW_HIDE);
        ShowWindow(cover.0, SW_HIDE);
        require(raise(browser.0, HWND_TOP), "raise other-monitor browser")?;
        require(
            follow_game(hud.0, game.0) && above(browser.0, hud.0) && above(hud.0, game.0),
            "other-monitor ordering",
        )?;
        let mut hr = RECT::default();
        let mut br = RECT::default();
        let mut intersection = RECT::default();
        GetWindowRect(hud.0, &mut hr);
        GetWindowRect(browser.0, &mut br);
        require(
            IntersectRect(&mut intersection, &hr, &br) == 0,
            "browser does not cover HUD region",
        )?;
        require(raise(cover.0, HWND_TOP), "raise overlapping window")?;
        for _ in 0..100 {
            require(
                follow_game(hud.0, game.0) && above(cover.0, hud.0) && above(hud.0, game.0),
                "cover remains above HUD after repeated sync",
            )?;
        }
        GetWindowRect(cover.0, &mut br);
        require(
            IntersectRect(&mut intersection, &hr, &br) != 0,
            "same-monitor cover overlaps HUD",
        )?;
        SetWindowPos(
            cover.0,
            null_mut(),
            hr.left + 100,
            hr.top,
            100,
            84,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
        );
        require(follow_game(hud.0, game.0) && above(cover.0, hud.0), "partial cover")?;
        require(
            raise(game.0, HWND_TOP) && follow_game(hud.0, game.0) && above(hud.0, cover.0),
            "return game above covering app",
        )?;
        SetWindowPos(
            hud.0,
            null_mut(),
            -29800,
            -29700,
            230,
            90,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
        );
        GetWindowRect(hud.0, &mut hr);
        require(follow_game(hud.0, game.0), "follow manually moved HUD")?;
        GetWindowRect(hud.0, &mut br);
        require(
            hr.left == br.left
                && hr.top == br.top
                && hr.right == br.right
                && hr.bottom == br.bottom,
            "stacking preserves manual position and size",
        )?;
        ShowWindow(game.0, SW_HIDE);
        require(!follow_game(hud.0, game.0) && IsWindowVisible(hud.0) == 0, "hidden target")?;
        require(raise(game.0, HWND_TOP) && follow_game(hud.0, game.0), "restore hidden target")?;
        ShowWindow(game.0, SW_SHOWMINNOACTIVE);
        require(
            IsIconic(game.0) != 0 && !follow_game(hud.0, game.0) && IsWindowVisible(hud.0) == 0,
            "minimized target",
        )?;
        ShowWindow(game.0, SW_SHOWNOACTIVATE);
        require(follow_game(hud.0, game.0), "restore minimized target")?;
        require(raise(game.0, HWND_TOPMOST), "topmost fixture game")?;
        require(
            !follow_game_with_foreground(hud.0, game.0, || browser.0)
                && IsWindowVisible(hud.0) == 0
                && !topmost(hud.0),
            "unfocused topmost target hides and demotes HUD",
        )?;
        require(
            follow_game_with_foreground(hud.0, game.0, || game.0)
                && topmost(hud.0)
                && above(hud.0, game.0),
            "foreground topmost game promotes HUD",
        )?;
        require(raise(cover.0, HWND_TOPMOST), "topmost covering fixture")?;
        for _ in 0..100 {
            require(
                follow_game_with_foreground(hud.0, game.0, || game.0)
                    && above(cover.0, hud.0)
                    && above(hud.0, game.0),
                "topmost cover stays above HUD",
            )?;
        }
        require(
            !follow_game_with_foreground(hud.0, game.0, || browser.0)
                && IsWindowVisible(hud.0) == 0
                && !topmost(hud.0),
            "Alt-Tab hides and demotes promoted HUD",
        )?;
        require(
            follow_game_with_foreground(hud.0, game.0, || game.0) && topmost(hud.0),
            "fullscreen focus return restores HUD",
        )?;
        let focus_reads = std::cell::Cell::new(0);
        require(
            !follow_game_with_foreground(hud.0, game.0, || {
                let n = focus_reads.get();
                focus_reads.set(n + 1);
                if n == 0 {
                    game.0
                } else {
                    browser.0
                }
            }) && IsWindowVisible(hud.0) == 0
                && !topmost(hud.0),
            "focus changed during synchronization hides and demotes HUD",
        )?;
        require(
            follow_game_with_foreground(hud.0, game.0, || game.0),
            "restore before fullscreen minimize",
        )?;
        ShowWindow(game.0, SW_SHOWMINNOACTIVE);
        require(
            !follow_game_with_foreground(hud.0, game.0, || game.0)
                && IsWindowVisible(hud.0) == 0
                && !topmost(hud.0),
            "minimized fullscreen target demotes HUD",
        )?;
        ShowWindow(game.0, SW_SHOWNOACTIVATE);
        require(
            raise(game.0, HWND_NOTOPMOST)
                && follow_game(hud.0, game.0)
                && !topmost(hud.0)
                && above(cover.0, hud.0),
            "normal band recovery below topmost cover",
        )?;
        require(
            raise(hud.0, HWND_TOPMOST)
                && follow_game(hud.0, game.0)
                && GetWindowLongPtrW(hud.0, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST == 0,
            "accidental HUD promotion recovered",
        )?;
        let backdrop = create(-30000, -30000, 1000, 800, normal | WS_EX_LAYERED)?;
        let codex = create(-29920, -29920, 840, 640, WS_EX_TOOLWINDOW | WS_EX_LAYERED)?;
        let show_codex = || follow(codex.0, backdrop.0, game.0, || game.0);
        let codex_is_above_backdrop = || {
            IsWindowVisible(codex.0) != 0
                && IsWindowVisible(backdrop.0) != 0
                && topmost(codex.0) == topmost(backdrop.0)
                && above(codex.0, backdrop.0)
                && above(backdrop.0, game.0)
        };
        require(
            follow_game(backdrop.0, game.0) && show_codex() && codex_is_above_backdrop(),
            "Codex opens above the normal game backdrop",
        )?;
        require(
            follow_hud(hud.0, game.0, backdrop.0)
                && above(codex.0, hud.0)
                && above(hud.0, backdrop.0),
            "Retained minimap belongs between the Codex and its backdrop",
        )?;
        ShowWindow(codex.0, SW_HIDE);
        ShowWindow(backdrop.0, SW_HIDE);
        require(
            follow_hud(hud.0, game.0, null_mut()) && above(hud.0, game.0),
            "Minimap returns to the game when the Codex closes",
        )?;
        ShowWindow(backdrop.0, SW_HIDE);
        require(
            raise(game.0, HWND_TOPMOST)
                && follow_game_with_foreground(backdrop.0, game.0, || game.0)
                && show_codex()
                && codex_is_above_backdrop(),
            "Codex opens above the topmost game backdrop",
        )?;
        suspend_topmost_codex(codex.0, backdrop.0);
        require(
            IsWindowVisible(codex.0) == 0
                && IsWindowVisible(backdrop.0) == 0
                && !topmost(codex.0)
                && !topmost(backdrop.0),
            "switching away hides and demotes the topmost Codex and backdrop",
        )?;
        require(
            follow_game_with_foreground(backdrop.0, game.0, || game.0)
                && show_codex()
                && codex_is_above_backdrop(),
            "retained Codex reopens above the topmost game backdrop",
        )?;
        ShowWindow(codex.0, SW_HIDE);
        ShowWindow(backdrop.0, SW_HIDE);
        require(
            raise(game.0, HWND_NOTOPMOST)
                && follow_game(backdrop.0, game.0)
                && show_codex()
                && codex_is_above_backdrop(),
            "retained Codex reopens in the normal game window band",
        )?;
        ShowWindow(backdrop.0, SW_HIDE);
        require(
            !show_codex() && IsWindowVisible(codex.0) == 0,
            "Codex cannot show against an unavailable backdrop",
        )?;
        game.close();
        require(!follow_game(hud.0, game.0) && IsWindowVisible(hud.0) == 0, "destroyed target")?;
        require(foreground == GetForegroundWindow(), "foreground focus preserved")?;
        println!(
            "{}",
            json!({
                "status": "passed",
                "gameRead": false,
                "actualWindowsModified": false,
                "visibleHudLaunched": false,
                "offscreenOwnedFixtures": 7,
                "codexBackdropOrdering": true,
                "otherMonitor": true,
                "overlappingWindow": true,
                "partialCover": true,
                "returnToGame": true,
                "hudPeersKeepStableOrder": true,
                "manualPositionPreserved": true,
                "repeatedSyncs": 100,
                "hiddenMinimizedDestroyed": true,
                "topmostForegroundFollow": true,
                "topmostCoverPreserved": true,
                "topmostFocusLossDemotes": true,
                "focusRaceDemotes": true,
                "normalBandRecovery": true,
                "accidentalPromotionRecovered": true,
                "foregroundPreserved": true
            })
        );
        Ok(())
    }
}
