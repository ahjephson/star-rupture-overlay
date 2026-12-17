//! Codex-style scrollbar for the native licence document.
use super::{NOTICES_TEXT, State};
use crate::desktop::panel::{BODY, CYAN, INK, RULE, fill};
use std::{mem::zeroed, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{
        Controls::*,
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

const BAR: i32 = 249;

pub(super) fn install(state: &State) {
    let window = state.window.get();
    // SAFETY: The dialog owns both controls on this thread. Its boxed state outlives
    // the subclasses, which remove themselves when their HWNDs are destroyed.
    unsafe {
        SetWindowSubclass(
            GetDlgItem(window, BAR),
            Some(bar_proc),
            0,
            std::ptr::from_ref(state) as usize,
        );
        SetWindowSubclass(
            GetDlgItem(window, NOTICES_TEXT),
            Some(edit_proc),
            0,
            std::ptr::from_ref(state) as usize,
        );
    }
}

pub(super) fn layout(window: HWND, dark: bool) {
    // SAFETY: Both controls belong to the dialog. The coordinates are mapped using
    // initialized local structures, and the formatting message borrows its rectangle.
    unsafe {
        let edit = GetDlgItem(window, NOTICES_TEXT);
        let bar = GetDlgItem(window, BAR);
        let dpi = GetDpiForWindow(edit).max(96) as i32;
        let x_pad = 18 * dpi / 96;
        let y_pad = 12 * dpi / 96;
        let mut body = RECT::default();
        GetClientRect(window, &mut body);
        let mut outer = RECT::default();
        GetWindowRect(edit, &mut outer);
        let mut start = POINT {
            x: outer.left,
            y: outer.top,
        };
        MapWindowPoints(null_mut(), window, &mut start, 1);
        let height = outer.bottom - outer.top;
        let right = body.right - start.x;
        let bar_width = if dark {
            x_pad
        } else {
            0
        };
        let style = GetWindowLongW(edit, GWL_STYLE) as u32;
        let scroll_style = if dark {
            style & !WS_VSCROLL
        } else {
            style | WS_VSCROLL
        };
        if style != scroll_style {
            SetWindowLongW(edit, GWL_STYLE, scroll_style as i32);
        }
        SetWindowPos(
            edit,
            null_mut(),
            0,
            0,
            right - start.x - bar_width,
            height,
            SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED,
        );
        let mut client = RECT::default();
        GetClientRect(edit, &mut client);
        let inset = RECT {
            left: x_pad,
            top: y_pad,
            right: (client.right - x_pad).max(x_pad + 1),
            bottom: (client.bottom - y_pad).max(y_pad + 1),
        };
        SendMessageW(edit, EM_SETRECT, 0, std::ptr::from_ref(&inset) as isize);
        if dark {
            SetWindowPos(
                bar,
                HWND_TOP,
                right - bar_width,
                start.y,
                bar_width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            InvalidateRect(bar, std::ptr::null(), 0);
        } else {
            ShowWindow(bar, SW_HIDE);
        }
    }
}

struct Scroll {
    first: i32,
    last: i32,
    track: RECT,
    thumb: RECT,
}

impl Scroll {
    fn read(bar: HWND, edit: HWND) -> Option<Self> {
        // SAFETY: The sibling controls supply their current bounds, font and line counts.
        // This DC is released and any borrowed font is restored before returning.
        unsafe {
            let mut bounds = RECT::default();
            let mut text = RECT::default();
            GetClientRect(bar, &mut bounds);
            SendMessageW(edit, EM_GETRECT, 0, (&raw mut text) as isize);
            let dc = GetDC(edit);
            if dc.is_null() {
                return None;
            }
            let font = SendMessageW(edit, WM_GETFONT, 0, 0) as HFONT;
            let previous = if font.is_null() {
                null_mut()
            } else {
                SelectObject(dc, font)
            };
            let mut metric: TEXTMETRICW = zeroed();
            let measured = GetTextMetricsW(dc, &mut metric) != 0;
            if !previous.is_null() {
                SelectObject(dc, previous);
            }
            ReleaseDC(edit, dc);
            if !measured || metric.tmHeight <= 0 {
                return None;
            }
            let lines = SendMessageW(edit, EM_GETLINECOUNT, 0, 0) as i32;
            let visible = ((text.bottom - text.top) / metric.tmHeight).max(1);
            let last = (lines - visible).max(0);
            let height = text.bottom - text.top;
            if last == 0 || height < 16 {
                return None;
            }
            let first = (SendMessageW(edit, EM_GETFIRSTVISIBLELINE, 0, 0) as i32).clamp(0, last);
            let grip = ratio(height, visible, lines).clamp(12, height);
            let top = text.top + ratio(height - grip, first, last);
            let width = (3 * GetDpiForWindow(bar).max(96) as i32 / 96).min(bounds.right);
            let left = (bounds.right - width) / 2;
            Some(Self {
                first,
                last,
                track: RECT {
                    left: left + 1,
                    right: left + width - 1,
                    top: text.top,
                    bottom: text.bottom,
                },
                thumb: RECT {
                    left,
                    right: left + width,
                    top,
                    bottom: top + grip,
                },
            })
        }
    }

    fn line_at(&self, thumb_top: i32) -> i32 {
        let travel = self.track.bottom - self.track.top - (self.thumb.bottom - self.thumb.top);
        if travel <= 0 {
            return 0;
        }
        ratio((thumb_top - self.track.top).clamp(0, travel), self.last, travel)
    }
}

fn ratio(a: i32, b: i32, divisor: i32) -> i32 {
    ((i64::from(a) * i64::from(b) + i64::from(divisor) / 2) / i64::from(divisor)) as i32
}

fn paint(bar: HWND, edit: HWND, dc: HDC, dragging: bool) {
    // SAFETY: The borrowed DC is scoped to a paint or print message, and all shapes
    // clip to the scroll control's client area.
    unsafe {
        let mut bounds = RECT::default();
        GetClientRect(bar, &mut bounds);
        let saved = SaveDC(dc);
        if saved == 0 {
            return;
        }
        fill(dc, &bounds, BODY);
        if let Some(scroll) = Scroll::read(bar, edit) {
            fill(dc, &scroll.track, RULE);
            fill(
                dc,
                &scroll.thumb,
                if dragging {
                    CYAN
                } else {
                    INK
                },
            );
        }
        RestoreDC(dc, saved);
    }
}

unsafe extern "system" fn bar_proc(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: The dialog retains this State throughout the child subclass lifetime.
    let state = unsafe { &*(data as *const State) };
    // SAFETY: Both controls are siblings owned by the live dialog on this thread.
    let edit = unsafe { GetDlgItem(GetParent(window), NOTICES_TEXT) };
    let drag = &state.notices_scroll_drag;
    let y = (l >> 16) as i16 as i32;
    match message {
        WM_NCDESTROY => {
            // SAFETY: This callback unregisters only its own subclass.
            unsafe { RemoveWindowSubclass(window, Some(bar_proc), id) };
        }
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            // SAFETY: BeginPaint and EndPaint are paired for this live child HWND.
            unsafe {
                let mut buffer = PAINTSTRUCT::default();
                let dc = BeginPaint(window, &mut buffer);
                paint(window, edit, dc, drag.get().is_some());
                EndPaint(window, &buffer);
            }
            return 0;
        }
        WM_PRINT | WM_PRINTCLIENT if w != 0 => {
            paint(window, edit, w as HDC, drag.get().is_some());
            return 0;
        }
        WM_LBUTTONDOWN => {
            if let Some(scroll) = Scroll::read(window, edit) {
                let grab = if (scroll.thumb.top..scroll.thumb.bottom).contains(&y) {
                    y - scroll.thumb.top
                } else {
                    (scroll.thumb.bottom - scroll.thumb.top) / 2
                };
                drag.set(Some(grab));
                // SAFETY: Capture keeps drag messages on this child; the edit receives only
                // the relative line count and retains its text selection and focus.
                unsafe {
                    SetCapture(window);
                    SendMessageW(
                        edit,
                        EM_LINESCROLL,
                        0,
                        (scroll.line_at(y - grab) - scroll.first) as isize,
                    );
                    InvalidateRect(window, std::ptr::null(), 0);
                }
            }
            return 0;
        }
        WM_MOUSEMOVE if let Some(grab) = drag.get() => {
            if let Some(scroll) = Scroll::read(window, edit) {
                // SAFETY: The edit receives a relative line count on the same UI thread.
                unsafe {
                    SendMessageW(
                        edit,
                        EM_LINESCROLL,
                        0,
                        (scroll.line_at(y - grab) - scroll.first) as isize,
                    )
                };
            }
            return 0;
        }
        WM_LBUTTONUP | WM_CANCELMODE | WM_CAPTURECHANGED => {
            if drag.take().is_some() {
                // SAFETY: Release capture only when this control still owns it.
                unsafe {
                    if GetCapture() == window {
                        ReleaseCapture();
                    }
                    InvalidateRect(window, std::ptr::null(), 0);
                }
            }
            return 0;
        }
        WM_MOUSEWHEEL => {
            // SAFETY: Forward the original wheel message to this dialog's native edit control.
            return unsafe { SendMessageW(edit, message, w, l) };
        }
        _ => {}
    }
    // SAFETY: Pass unhandled messages through the child control's live subclass chain.
    unsafe { DefSubclassProc(window, message, w, l) }
}

fn wheel_lines() -> u32 {
    let mut lines = 3;
    // SAFETY: This query writes one UINT into the initialized local value.
    unsafe { SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, (&raw mut lines).cast(), 0) };
    lines
}

fn wheel(edit: HWND, state: &State, w: WPARAM) {
    let delta = (w >> 16) as i16 as i32;
    let pending = state.notices_wheel_delta.get() + delta;
    let steps = pending / WHEEL_DELTA as i32;
    state.notices_wheel_delta.set(pending % WHEEL_DELTA as i32);
    if steps == 0 {
        return;
    }
    let lines = wheel_lines();
    // SAFETY: The live, multiline edit receives only scalar scroll commands.
    unsafe {
        if lines == u32::MAX {
            let direction = if steps > 0 {
                SB_PAGEUP
            } else {
                SB_PAGEDOWN
            };
            for _ in 0..steps.unsigned_abs() {
                SendMessageW(edit, EM_SCROLL, direction as usize, 0);
            }
        } else if lines != 0 {
            let lines = i32::try_from(lines).unwrap_or(i32::MAX);
            SendMessageW(edit, EM_LINESCROLL, 0, (-steps).saturating_mul(lines) as isize);
        }
    }
}

/// # Safety
/// Win32 supplies a live subclassed edit owned by the dialog and the dialog's stable State.
unsafe extern "system" fn edit_proc(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    if message == WM_MOUSEWHEEL {
        // SAFETY: The dialog retains this State throughout the child subclass lifetime.
        wheel(window, unsafe { &*(data as *const State) }, w);
        return 0;
    }
    // SAFETY: This callback unregisters only its own subclass and forwards native edit messages.
    unsafe {
        if message == WM_NCDESTROY {
            RemoveWindowSubclass(window, Some(edit_proc), id);
        }
        let result = DefSubclassProc(window, message, w, l);
        if matches!(
            message,
            WM_VSCROLL
                | EM_SCROLL
                | WM_KEYDOWN
                | WM_CHAR
                | WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_MOUSEMOVE
                | WM_TIMER
                | WM_SETTEXT
                | EM_LINESCROLL
                | EM_SCROLLCARET
                | EM_SETRECT
        ) {
            let bar = GetDlgItem(GetParent(window), BAR);
            if !bar.is_null() {
                InvalidateRect(bar, std::ptr::null(), 0);
            }
        }
        result
    }
}

pub(super) fn verify(window: HWND) -> anyhow::Result<()> {
    // SAFETY: The fixture owns the dialog and its sibling controls. Messages use only
    // scalar values, and the original line position is restored before returning.
    unsafe {
        let edit = GetDlgItem(window, NOTICES_TEXT);
        let bar = GetDlgItem(window, BAR);
        anyhow::ensure!(
            IsWindowVisible(bar) != 0 || GetWindowLongW(bar, GWL_STYLE) as u32 & WS_VISIBLE != 0,
            "Dark licence scrollbar was not enabled"
        );
        let initial = Scroll::read(bar, edit)
            .ok_or_else(|| anyhow::anyhow!("Licence scrollbar range unavailable"))?;
        if wheel_lines() != 0 {
            let wheel_down = ((-(WHEEL_DELTA as i16)) as u16 as usize) << 16;
            for target in [edit, bar, window] {
                SendMessageW(target, WM_MOUSEWHEEL, wheel_down, 0);
                let line = SendMessageW(edit, EM_GETFIRSTVISIBLELINE, 0, 0) as i32;
                SendMessageW(edit, EM_LINESCROLL, 0, (initial.first - line) as isize);
                anyhow::ensure!(
                    line > initial.first,
                    "Licence mouse-wheel scrolling did not move the text"
                );
            }
        }
        let point = |y: i32| (y as u16 as isize) << 16;
        let grab = (initial.thumb.bottom - initial.thumb.top) / 2;
        SendMessageW(bar, WM_LBUTTONDOWN, 0, point(initial.thumb.top + grab));
        SendMessageW(bar, WM_MOUSEMOVE, 0, point(initial.track.bottom - grab));
        SendMessageW(bar, WM_LBUTTONUP, 0, point(initial.track.bottom - grab));
        let last = SendMessageW(edit, EM_GETFIRSTVISIBLELINE, 0, 0) as i32;
        SendMessageW(edit, EM_LINESCROLL, 0, (initial.first - last) as isize);
        anyhow::ensure!(
            last >= initial.last.saturating_sub(1),
            "Dragging did not reach the end of the notices"
        );
        anyhow::ensure!(
            SendMessageW(edit, EM_GETFIRSTVISIBLELINE, 0, 0) as i32 == initial.first,
            "Licence test did not restore the original scroll position"
        );
    }
    Ok(())
}
