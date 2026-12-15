//! Non-activating companion for the minimap's cursor-only zoom controls.
use super::{Result, focused, wide};
use crate::desktop::panel::{ACTIVE_ROW, CYAN, EDGE, FRAME, INK, fill, rgb};
use std::{cell::Cell, mem::size_of, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::WM_MOUSELEAVE,
        Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
        WindowsAndMessaging::*,
    },
};

pub(crate) const CLASS: &str = "StarRuptureMinimapZoom";
const HEIGHT: i32 = 26;
const BUTTON: i32 = 26;
const WIDTH: i32 = BUTTON * 2 + 48;
const INSET: i32 = 5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Zoom {
    Farthest,
    Wide,
    #[default]
    Normal,
    Close,
    Closer,
    Near,
    Nearest,
}

impl Zoom {
    pub(super) const LEVELS: [Self; 7] = [
        Self::Farthest,
        Self::Wide,
        Self::Normal,
        Self::Close,
        Self::Closer,
        Self::Near,
        Self::Nearest,
    ];

    fn percent(self) -> u8 {
        50 + 25 * self as u8
    }

    pub(super) fn scale(self) -> f64 {
        f64::from(self.percent()) / 100.
    }

    pub(super) fn needs_wide_tiles(self) -> bool {
        self == Self::Farthest
    }

    fn step(self, action: Action) -> Option<Self> {
        let delta = match action {
            Action::Out => -1,
            Action::In => 1,
        };
        Self::LEVELS.get((self as usize).checked_add_signed(delta)?).copied()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Out,
    In,
}

fn hit(l: isize) -> Option<Action> {
    let x = l as u16 as i16 as i32;
    let y = (l >> 16) as u16 as i16 as i32;
    if !(0..HEIGHT).contains(&y) {
        return None;
    }
    match x {
        0..BUTTON => Some(Action::Out),
        x if (WIDTH - BUTTON..WIDTH).contains(&x) => Some(Action::In),
        _ => None,
    }
}

pub(super) fn cursor_visible() -> bool {
    let mut cursor = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: The initialized local has the correct size and is writable for this query.
    unsafe { GetCursorInfo(&mut cursor) != 0 && cursor.flags & CURSOR_SHOWING != 0 }
}

#[derive(Default)]
struct State {
    game: Cell<HWND>,
    level: Cell<Zoom>,
    pressed: Cell<Option<Action>>,
    hovered: Cell<Option<Action>>,
}

pub(super) struct Controls {
    window: HWND,
    state: Box<State>,
    position: Cell<Option<POINT>>,
}

impl Controls {
    pub(super) fn new() -> Result<Self> {
        let class = wide(CLASS);
        // SAFETY: The module and shared cursor are queried using documented sentinel arguments.
        let (module, cursor) =
            unsafe { (GetModuleHandleW(std::ptr::null()), LoadCursorW(null_mut(), IDC_ARROW)) };
        let definition = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: module,
            hCursor: cursor,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        let state = Box::<State>::default();
        // SAFETY: The class/name and stable state box remain live through creation. Controls
        // destroys its HWND before releasing the box.
        let window = unsafe {
            RegisterClassW(&definition);
            CreateWindowExW(
                crate::stacking::EXTENDED_STYLE & !WS_EX_TRANSPARENT,
                class.as_ptr(),
                wide("Minimap zoom").as_ptr(),
                WS_POPUP,
                0,
                0,
                WIDTH,
                HEIGHT,
                null_mut(),
                null_mut(),
                module,
                (&*state as *const State).cast(),
            )
        };
        if window.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let controls = Self {
            window,
            state,
            position: Cell::new(None),
        };
        // SAFETY: Only the owned layered window is configured; native opacity is a scalar.
        if unsafe { SetLayeredWindowAttributes(window, 0, 255, LWA_ALPHA) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(controls)
    }

    pub(super) fn level(&self) -> Zoom {
        self.state.level.get()
    }

    pub(super) fn show(&self, game: HWND, anchor: HWND, side: i32, origin: POINT) {
        self.state.game.set(game);
        let position = POINT {
            x: origin.x + side - WIDTH - INSET,
            y: origin.y + INSET,
        };
        if self.position.get().is_none_or(|old| old.x != position.x || old.y != position.y) {
            self.state.pressed.set(None);
            // SAFETY: Move only our window, without activation or any z-order change.
            if unsafe {
                SetWindowPos(
                    self.window,
                    null_mut(),
                    position.x,
                    position.y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                )
            } == 0
            {
                self.hide();
                return;
            }
            self.position.set(Some(position));
        }
        if !crate::stacking::follow_companion(self.window, anchor, game) {
            self.hide();
        }
    }

    pub(super) fn hide(&self) {
        if self.state.game.replace(null_mut()).is_null() {
            return;
        }
        self.state.pressed.set(None);
        self.state.hovered.set(None);
        // SAFETY: Both calls affect only the owned window; invalidation resets hover on next show.
        unsafe {
            ShowWindow(self.window, SW_HIDE);
            InvalidateRect(self.window, std::ptr::null(), 0);
        }
    }
}

impl Drop for Controls {
    fn drop(&mut self) {
        // SAFETY: The callback state remains boxed until the UI-thread-owned window is destroyed.
        unsafe { DestroyWindow(self.window) };
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: usize, l: isize) -> isize {
    if message == WM_NCCREATE {
        // SAFETY: Win32 supplies a live CREATESTRUCTW and the owner retains its state box.
        unsafe {
            let create = &*(l as *const CREATESTRUCTW);
            SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        return 1;
    }
    // SAFETY: Only WM_NCCREATE stores a pointer, whose owner keeps it live through teardown.
    let state = unsafe { (GetWindowLongPtrW(window, GWLP_USERDATA) as *const State).as_ref() };
    if let Some(state) = state {
        match message {
            WM_MOUSEACTIVATE => return MA_NOACTIVATE as isize,
            WM_NCHITTEST if !focused(state.game.get()) || !cursor_visible() => {
                return HTTRANSPARENT as isize;
            }
            WM_MOUSEMOVE => {
                let active = hit(l).filter(|action| state.level.get().step(*action).is_some());
                if state.hovered.replace(active) != active {
                    let mut tracking = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: window,
                        dwHoverTime: 0,
                    };
                    // SAFETY: Both calls borrow the owned window and a live tracking structure.
                    unsafe {
                        TrackMouseEvent(&mut tracking);
                        InvalidateRect(window, std::ptr::null(), 0);
                    }
                }
                return 0;
            }
            WM_MOUSELEAVE => {
                state.pressed.set(None);
                state.hovered.set(None);
                // SAFETY: Invalidates only the owned window.
                unsafe { InvalidateRect(window, std::ptr::null(), 0) };
                return 0;
            }
            WM_LBUTTONDOWN => {
                state.pressed.set(hit(l));
                return 0;
            }
            WM_LBUTTONUP => {
                if let Some(action) = state.pressed.take().filter(|action| hit(l) == Some(*action))
                    && focused(state.game.get())
                    && cursor_visible()
                    && let Some(level) = state.level.get().step(action)
                {
                    state.level.set(level);
                    // SAFETY: Invalidates only the owned window.
                    unsafe { InvalidateRect(window, std::ptr::null(), 0) };
                }
                return 0;
            }
            WM_PRINTCLIENT if w != 0 => {
                // SAFETY: WM_PRINTCLIENT supplies a live caller-owned DC for this synchronous paint.
                unsafe { paint_bar(w as HDC, state) };
                return 0;
            }
            WM_PAINT => {
                // SAFETY: WM_PAINT belongs to our HWND; BeginPaint and EndPaint share this record.
                unsafe {
                    let mut paint = PAINTSTRUCT::default();
                    let dc = BeginPaint(window, &mut paint);
                    if !dc.is_null() {
                        paint_bar(dc, state);
                    }
                    EndPaint(window, &paint);
                }
                return 0;
            }
            _ => {}
        }
    }
    // SAFETY: Original message parameters and any Win32-owned data remain valid for default handling.
    unsafe { DefWindowProcW(window, message, w, l) }
}

unsafe fn paint_bar(dc: HDC, state: &State) {
    let rect = |left, right| RECT {
        left,
        right,
        top: 0,
        bottom: HEIGHT,
    };
    let level = state.level.get();
    // SAFETY: The caller owns the active paint DC and the stack rectangles live through each draw.
    unsafe {
        let original = SaveDC(dc);
        SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT));
        fill(dc, &rect(0, WIDTH), EDGE);
        fill(
            dc,
            &RECT {
                left: 1,
                top: 1,
                right: WIDTH - 1,
                bottom: HEIGHT - 1,
            },
            FRAME,
        );
        for (action, label, left, right) in
            [(Action::Out, "−", 1, BUTTON), (Action::In, "+", WIDTH - BUTTON, WIDTH - 1)]
        {
            let mut button = RECT {
                left,
                right,
                top: 1,
                bottom: HEIGHT - 1,
            };
            let ink = if level.step(action).is_none() {
                rgb(100, 113, 124)
            } else if state.hovered.get() == Some(action) {
                fill(dc, &button, ACTIVE_ROW);
                CYAN
            } else {
                INK
            };
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, ink);
            DrawTextW(
                dc,
                wide(label).as_ptr(),
                -1,
                &mut button,
                DT_SINGLELINE | DT_CENTER | DT_VCENTER,
            );
        }
        SetTextColor(dc, INK);
        DrawTextW(
            dc,
            wide(&format!("{}%", level.percent())).as_ptr(),
            -1,
            &mut rect(BUTTON, WIDTH - BUTTON),
            DT_SINGLELINE | DT_CENTER | DT_VCENTER,
        );
        if original != 0 {
            RestoreDC(dc, original);
        }
    }
}

pub(in crate::compass) fn self_test(directory: &std::path::Path) -> Result<()> {
    let control = Controls::new()?;
    let mut surface = super::Surface::new(WIDTH, HEIGHT)?;
    // SAFETY: This query borrows the current foreground window handle.
    let foreground = unsafe { GetForegroundWindow() };
    // SAFETY: The scalar test message targets the owned, hidden zoom window.
    if unsafe { SendMessageW(control.window, WM_MOUSEACTIVATE, 0, 0) } != MA_NOACTIVATE as isize {
        return Err("Minimap zoom activates its window".into());
    }
    for (name, level, hover) in [
        ("wide", Zoom::Farthest, None),
        ("normal", Zoom::Normal, Some(Action::In)),
        ("close", Zoom::Nearest, None),
    ] {
        control.state.level.set(level);
        control.state.hovered.set(hover);
        // SAFETY: The hidden window paints synchronously into the owned DIB. After flushing
        // GDI, both pixel buffers are valid, disjoint and of the same length.
        unsafe {
            SendMessageW(control.window, WM_PRINTCLIENT, surface.dc as usize, 0);
            GdiFlush();
            std::ptr::copy_nonoverlapping(
                surface.bits.as_ptr(),
                surface.pixels.as_mut_ptr(),
                surface.pixels.len(),
            );
        }
        super::super::write_bmp(&directory.join(format!("minimap-zoom-{name}.bmp")), &surface)?;
    }
    // SAFETY: This query borrows the current foreground window handle.
    if unsafe { GetForegroundWindow() } != foreground {
        return Err("Minimap zoom diagnostic changed the foreground window".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_steps_stop_at_both_limits_and_only_buttons_hit() {
        assert_eq!(Zoom::LEVELS.map(Zoom::percent), [50, 75, 100, 125, 150, 175, 200]);
        assert_eq!(Zoom::Farthest.step(Action::Out), None);
        assert_eq!(Zoom::Nearest.step(Action::In), None);
        for pair in Zoom::LEVELS.windows(2) {
            assert_eq!(pair[0].step(Action::In), Some(pair[1]));
            assert_eq!(pair[1].step(Action::Out), Some(pair[0]));
        }
        let button_at = |x| hit((((HEIGHT / 2) << 16) | x) as isize);
        assert_eq!(button_at(BUTTON / 2), Some(Action::Out));
        assert_eq!(button_at(WIDTH / 2), None);
        assert_eq!(button_at(WIDTH - BUTTON / 2), Some(Action::In));
        assert_eq!(hit((HEIGHT << 16) as isize), None);
    }
}
