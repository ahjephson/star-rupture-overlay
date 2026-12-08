//! Palette and frame geometry shared by the desktop panels.
use windows_sys::Win32::{
    Foundation::{COLORREF, POINT, RECT},
    Graphics::Gdi::*,
};

pub(crate) const FONT_FAMILY: &str = "Oxanium";

pub(crate) const fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
    red as COLORREF | (green as COLORREF) << 8 | (blue as COLORREF) << 16
}

pub(crate) const OUTSIDE: COLORREF = rgb(11, 15, 19);
pub(crate) const BODY: COLORREF = rgb(17, 23, 29);
pub(crate) const FRAME: COLORREF = rgb(23, 30, 37);
pub(crate) const RULE: COLORREF = rgb(50, 62, 72);
pub(crate) const EDGE: COLORREF = rgb(99, 117, 130);
pub(crate) const INK: COLORREF = rgb(237, 241, 245);
pub(crate) const MUTED: COLORREF = rgb(163, 177, 189);
pub(crate) const CYAN: COLORREF = rgb(111, 223, 232);
pub(crate) const ACTIVE_ROW: COLORREF = rgb(28, 56, 64);
pub(crate) const AMBER: COLORREF = rgb(255, 181, 87);

pub(crate) fn frame_points([width, height]: [i32; 2], tab_end: i32, step: i32) -> [POINT; 7] {
    let mut points = crate::window::hud_panel_points(width, height, 0);
    let bevel = points[2].x - points[1].x;
    points[1].x = tab_end;
    points[2].x = tab_end + bevel;
    points[2].y = step;
    points[3].y = step;
    points
}

/// # Safety
/// The caller supplies a live drawing DC and restores its previous state.
pub(crate) unsafe fn fill(dc: HDC, rect: &RECT, colour: COLORREF) {
    // SAFETY: The stock brush belongs to Windows and uses the colour of the borrowed DC.
    unsafe {
        SetDCBrushColor(dc, colour);
        FillRect(dc, rect, GetStockObject(DC_BRUSH) as HBRUSH);
    }
}

/// # Safety
/// The caller supplies a live drawing DC and restores its previous state.
pub(crate) unsafe fn polygon(dc: HDC, points: &[POINT], border: COLORREF, background: COLORREF) {
    // SAFETY: The selected pen and brush are stock objects. GDI reads the bounded points
    // synchronously, and the caller restores the DC state before returning.
    unsafe {
        SelectObject(dc, GetStockObject(DC_PEN));
        SelectObject(dc, GetStockObject(DC_BRUSH));
        SetDCPenColor(dc, border);
        SetDCBrushColor(dc, background);
        Polygon(dc, points.as_ptr(), points.len() as i32);
    }
}
