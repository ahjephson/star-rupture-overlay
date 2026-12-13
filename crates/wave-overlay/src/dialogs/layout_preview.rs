//! A scaled diagram of the saved game-client layout.
use super::{LAYOUT_PREVIEW, State, current_layout_preview, dirty, refresh_panel_layout};
use crate::{
    desktop::{panel, wide},
    window::{
        RenderSurface,
        panel_layout::{Mode, Offset, Preview},
    },
};
use std::ptr::null;
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::*,
    UI::{
        Controls::DRAWITEMSTRUCT,
        Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Edit {
    mode: Option<Mode>,
    draft: Option<Preview>,
}

impl Edit {
    pub(super) fn current(state: &State) -> Self {
        Self {
            mode: state.pending_mode.get(),
            draft: state.layout_draft.get(),
        }
    }

    fn restore(self, state: &State) {
        state.pending_mode.set(self.mode);
        state.layout_draft.set(self.draft);
    }

    pub(super) fn record_change(self, state: &State) {
        if self != Self::current(state) {
            state.layout_history.borrow_mut().push(self);
        }
    }
}

pub(super) fn undo(state: &State) {
    let previous = state.layout_history.borrow_mut().pop();
    if let Some(previous) = previous {
        previous.restore(state);
        refresh_panel_layout(state);
        dirty(state);
    }
}

#[derive(Clone, Copy)]
pub(super) struct Drag {
    preview: Preview,
    screen: RECT,
    panel: usize,
    start: Offset,
    previous: Edit,
    axis: Option<usize>,
}

impl Drag {
    fn update(mut self, point: Offset, constrain: bool) -> (Self, Preview) {
        let mut delta = [point[0] - self.start[0], point[1] - self.start[1]];
        let [x, y] = delta.map(i32::abs);
        if self.axis.is_none() && x.max(y) >= 3 {
            self.axis = Some(usize::from(y > x));
        }
        if constrain {
            if let Some(axis) = self.axis {
                delta[1 - axis] = 0;
            } else {
                delta = [0, 0];
            }
        }
        let preview = self.preview.moved(self.panel, delta, self.screen);
        (self, preview)
    }
}

pub(super) fn graph_area(mut rect: RECT) -> RECT {
    rect.bottom -= ((rect.bottom - rect.top) / 6).clamp(16, 28) + 4;
    rect
}

/// # Safety
/// The caller retains the stable dialog State until after its children are destroyed.
pub(super) unsafe fn install(state: &State) {
    // SAFETY: The child HWND and the retained state share the dialog's UI-thread lifetime.
    unsafe {
        SetWindowSubclass(
            GetDlgItem(state.window.get(), LAYOUT_PREVIEW),
            Some(input),
            0,
            std::ptr::from_ref(state) as usize,
        );
    }
}

/// # Safety
/// The subclass data points to the live parent dialog State supplied by install.
unsafe extern "system" fn input(
    window: HWND,
    message: u32,
    w: usize,
    l: isize,
    id: usize,
    data: usize,
) -> isize {
    // SAFETY: The dialog keeps this shared, interior-mutable State live through teardown.
    let state = unsafe { &*(data as *const State) };
    let point = [l as i16 as i32, (l >> 16) as i16 as i32];
    match message {
        WM_LBUTTONDOWN => {
            let Some(preview) = current_layout_preview(state) else {
                return 0;
            };
            let mut rect = RECT::default();
            // SAFETY: Query the owned child viewport into an initialized local rectangle.
            if unsafe { GetClientRect(window, &mut rect) } == 0 {
                return 0;
            }
            let (screen, panels) = preview.fit(graph_area(rect));
            if let Some(panel) = panels.iter().rposition(|r| {
                (r.left..r.right).contains(&point[0]) && (r.top..r.bottom).contains(&point[1])
            }) {
                state.layout_drag.set(Some(Drag {
                    preview,
                    screen,
                    panel,
                    start: point,
                    previous: Edit::current(state),
                    axis: None,
                }));
                // SAFETY: Capture only while dragging in this owned preview.
                unsafe { SetCapture(window) };
            }
            return 0;
        }
        WM_MOUSEMOVE | WM_LBUTTONUP if state.layout_drag.get().is_some() => {
            if let Some(drag) = state.layout_drag.get() {
                let (drag, preview) = drag.update(point, w & 0x0004 != 0); // MK_SHIFT
                state.layout_drag.set((message == WM_MOUSEMOVE).then_some(drag));
                let old = Edit::current(state);
                let next = if preview == drag.preview {
                    drag.previous
                } else {
                    Edit {
                        mode: Some(Mode::Custom),
                        draft: Some(preview),
                    }
                };
                next.restore(state);
                if message == WM_LBUTTONUP {
                    drag.previous.record_change(state);
                }
                if old.mode != next.mode || message == WM_LBUTTONUP {
                    refresh_panel_layout(state);
                    dirty(state);
                } else if old != next {
                    // SAFETY: Only the preview child needs repainting as the panel moves.
                    unsafe { InvalidateRect(window, null(), 0) };
                }
            }
            if message == WM_LBUTTONUP {
                // SAFETY: Release only this UI thread's capture for the preview.
                unsafe {
                    if GetCapture() == window {
                        ReleaseCapture();
                    }
                }
            }
            return 0;
        }
        WM_CAPTURECHANGED | WM_CANCELMODE => {
            if let Some(drag) = state.layout_drag.take() {
                drag.previous.restore(state);
                refresh_panel_layout(state);
                dirty(state);
            }
            // SAFETY: Cancel and release only if the child still owns capture.
            unsafe {
                if message == WM_CANCELMODE && GetCapture() == window {
                    ReleaseCapture();
                }
            }
        }
        WM_NCDESTROY => {
            // SAFETY: Remove this installed subclass as its child is destroyed.
            unsafe { RemoveWindowSubclass(window, Some(input), id) };
        }
        _ => {}
    }
    // SAFETY: Forward the original message with its parameters untouched.
    unsafe { DefSubclassProc(window, message, w, l) }
}

fn rgb([r, g, b]: [u8; 3]) -> u32 {
    u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16)
}

pub(super) fn draw(state: &State, item: &DRAWITEMSTRUCT, preview: Preview) {
    let rect = item.rcItem;
    let size = [rect.right - rect.left, rect.bottom - rect.top];
    let font = state.settings_font.get();
    if size.into_iter().any(|value| value <= 0) {
        return;
    }
    let mut buffer = state.layout_surface.borrow_mut();
    if buffer.as_ref().is_none_or(|surface| surface.size() != size) {
        *buffer = RenderSurface::new(item.hDC, size[0], size[1]);
    }
    if let Some(surface) = buffer.as_ref() {
        draw_frame(
            surface.dc(),
            RECT {
                right: size[0],
                bottom: size[1],
                ..Default::default()
            },
            preview,
            font,
        );
        // SAFETY: Present the completed off-screen bitmap within the borrowed owner-draw DC.
        unsafe {
            BitBlt(item.hDC, rect.left, rect.top, size[0], size[1], surface.dc(), 0, 0, SRCCOPY)
        };
    } else {
        draw_frame(item.hDC, rect, preview, font);
    }
}

fn draw_frame(dc: HDC, rect: RECT, preview: Preview, font: HFONT) {
    let legend_height = ((rect.bottom - rect.top) / 6).clamp(16, 28);
    let (screen, panels) = preview.fit(graph_area(rect));
    // SAFETY: The owner-draw message lends this DC during painting. Rectangles and text
    // buffers are initialized, and the DC's original state is restored before returning.
    unsafe {
        let saved = SaveDC(dc);
        if saved == 0 {
            return;
        }
        if !font.is_null() {
            SelectObject(dc, font);
        }
        panel::fill(dc, &rect, panel::BODY);
        panel::fill(dc, &screen, rgb([9, 15, 20]));
        let border = CreateSolidBrush(rgb([74, 88, 98]));
        if !border.is_null() {
            FrameRect(dc, &screen, border);
            DeleteObject(border);
        }
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, rgb([239, 244, 246]));
        let spacing = (rect.right - rect.left) / 3;
        let swatch = (legend_height / 2).max(5);
        for (index, (bounds, (label, color))) in panels
            .into_iter()
            .zip([
                ("Timer", [247, 170, 69]),
                ("Pins", [112, 215, 224]),
                ("Minimap", [162, 185, 136]),
            ])
            .enumerate()
        {
            let color = rgb(color);
            panel::fill(dc, &bounds, color);
            let x = rect.left + index as i32 * spacing + 4;
            let y = rect.bottom - (legend_height + swatch) / 2;
            panel::fill(
                dc,
                &RECT {
                    left: x,
                    top: y,
                    right: x + swatch,
                    bottom: y + swatch,
                },
                color,
            );
            let mut caption = RECT {
                left: x + swatch + 6,
                top: rect.bottom - legend_height,
                right: rect.left + (index as i32 + 1) * spacing,
                bottom: rect.bottom,
            };
            let text = wide(label);
            DrawTextW(
                dc,
                text.as_ptr(),
                (text.len() - 1) as i32,
                &mut caption,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
        }
        RestoreDC(dc, saved);
    }
}
