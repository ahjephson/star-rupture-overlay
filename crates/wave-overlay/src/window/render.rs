//! HUD geometry, alpha composition and GDI drawing on the UI thread.
use super::{rgb, wide};
use starrupture_observation_model::wave::HudFrame;
use std::mem::size_of;
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT, SIZE},
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::{GetClientRect, ULW_ALPHA, UpdateLayeredWindow},
};

pub(super) const STAGE_TOP_PADDING: i32 = 4;
const CONTENT_OFFSET_Y: i32 = 2;
pub(super) const BACKGROUND_ALPHA: u8 = 230;
const PANEL_EDGE: [u8; 3] = [220, 222, 218];
// Game-style panel: raised left tab, stepped top, one clipped corner.
pub(super) fn panel_points(width: i32, height: i32, inset: i32) -> [POINT; 7] {
    let cut = (height / 8).max(5);
    let tab = width * 26 / 100;
    let right = width - 1 - inset;
    let bottom = height - 1 - inset;
    [
        POINT {
            x: inset,
            y: inset,
        },
        POINT {
            x: tab,
            y: inset,
        },
        POINT {
            x: tab + cut,
            y: inset + cut,
        },
        POINT {
            x: right,
            y: inset + cut,
        },
        POINT {
            x: right,
            y: bottom - cut,
        },
        POINT {
            x: right - cut,
            y: bottom,
        },
        POINT {
            x: inset,
            y: bottom,
        },
    ]
}
fn panel_contains(x: usize, y: usize, width: usize, height: usize) -> bool {
    let cut = (height / 8).max(5);
    let tab = width * 26 / 100;
    x < width
        && y < height
        && (x <= tab || y >= (x - tab).min(cut))
        && x + y <= width.saturating_sub(1) + height.saturating_sub(1) - cut
}
fn layer_alpha(pixels: &mut [u8], width: usize, height: usize) {
    for (i, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let x = i % width;
        let y = i / width;
        if !panel_contains(x, y, width, height) {
            pixel.fill(0);
            continue;
        }
        let alpha = if pixel[..3] == [32, 30, 24] {
            BACKGROUND_ALPHA
        } else {
            255
        };
        for channel in &mut pixel[..3] {
            *channel = ((u16::from(*channel) * u16::from(alpha) + 127) / 255) as u8;
        }
        pixel[3] = alpha;
    }
}
struct MemoryDc(HDC);
impl Drop for MemoryDc {
    fn drop(&mut self) {
        // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match their
        // lengths. Owned GDI objects are restored/deselected before deletion; stock/system objects
        // remain borrowed.
        unsafe {
            DeleteDC(self.0);
        }
    }
}
struct GdiObject(HGDIOBJ);
impl Drop for GdiObject {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match
            // their lengths. Owned GDI objects are restored/deselected before deletion;
            // stock/system objects remain borrowed.
            unsafe {
                DeleteObject(self.0);
            }
        }
    }
}
struct Selection<'a> {
    dc: HDC,
    previous: HGDIOBJ,
    _object: &'a GdiObject,
}
impl GdiObject {
    fn select(&self, dc: HDC) -> Selection<'_> {
        Selection {
            dc,
            // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match
            // their lengths. Owned GDI objects are restored/deselected before deletion;
            // stock/system objects remain borrowed.
            previous: unsafe { SelectObject(dc, self.0) },
            _object: self,
        }
    }
}
impl Drop for Selection<'_> {
    fn drop(&mut self) {
        if !self.previous.is_null() && self.previous as isize != -1 {
            // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match
            // their lengths. Owned GDI objects are restored/deselected before deletion;
            // stock/system objects remain borrowed.
            unsafe {
                SelectObject(self.dc, self.previous);
            }
        }
    }
}
struct RenderSurface {
    // Drop restores the previous bitmap before these fields are released.
    _bitmap: GdiObject,
    dc: MemoryDc,
    previous_bitmap: HGDIOBJ,
    pixels: std::ptr::NonNull<u8>,
    width: i32,
    height: i32,
}
impl RenderSurface {
    fn new(screen: HDC, width: i32, height: i32) -> Option<Self> {
        // SAFETY: Win32 accepts the borrowed source DC or null; the returned compatible DC is owned
        // here and is released with DeleteDC after selected objects are restored.
        let dc = MemoryDc(unsafe { CreateCompatibleDC(screen) });
        if dc.0.is_null() {
            return None;
        }
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width;
        info.bmiHeader.biHeight = -height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut bits = std::ptr::null_mut();
        // SAFETY: BITMAPINFO has the required initialized header and bounded dimensions; the
        // writable bits out-pointer is local. The returned bitmap is owned and remains alive until
        // it is deselected and deleted.
        let bitmap = GdiObject(unsafe {
            CreateDIBSection(dc.0, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0)
        });
        if bitmap.0.is_null() {
            return None;
        }
        let pixels = std::ptr::NonNull::new(bits.cast::<u8>())?;
        // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match their
        // lengths. Owned GDI objects are restored/deselected before deletion; stock/system objects
        // remain borrowed.
        let previous_bitmap = unsafe { SelectObject(dc.0, bitmap.0) };
        if previous_bitmap.is_null() || previous_bitmap as isize == -1 {
            return None;
        }
        Some(Self {
            _bitmap: bitmap,
            dc,
            previous_bitmap,
            pixels,
            width,
            height,
        })
    }
    fn draw(&mut self, frame: &HudFrame) {
        let rect = RECT {
            right: self.width,
            bottom: self.height,
            ..RECT::default()
        };
        // SAFETY: The owned DIB exposes initialized width * height * 4 bytes; its bitmap remains
        // selected and alive through this UI-thread-only slice access. GdiFlush finishes native
        // writes first.
        unsafe {
            draw(self.dc.0, rect, frame);
            GdiFlush();
            // The selected top-down DIB owns width * height BGRA pixels until Drop.
            let pixels = std::slice::from_raw_parts_mut(
                self.pixels.as_ptr(),
                self.width as usize * self.height as usize * 4,
            );
            layer_alpha(pixels, self.width as usize, self.height as usize);
        }
    }
}
impl Drop for RenderSurface {
    fn drop(&mut self) {
        // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match their
        // lengths. Owned GDI objects are restored/deselected before deletion; stock/system objects
        // remain borrowed.
        unsafe {
            SelectObject(self.dc.0, self.previous_bitmap);
        }
    }
}
/// UI-thread render surface, retained until the client dimensions change.
#[derive(Default)]
pub(super) struct LayerRenderer {
    surface: Option<RenderSurface>,
}
impl LayerRenderer {
    fn surface(&mut self, screen: HDC, width: i32, height: i32) -> Option<&mut RenderSurface> {
        if self.surface.as_ref().is_none_or(|s| s.width != width || s.height != height) {
            self.surface = Some(RenderSurface::new(screen, width, height)?);
        }
        self.surface.as_mut()
    }
    /// # Safety
    /// window must be the live overlay and screen a borrowed paint DC on its UI thread; this
    /// renderer and its bitmap may not be accessed concurrently.
    pub(super) unsafe fn render(&mut self, window: HWND, screen: HDC, frame: &HudFrame) -> bool {
        let mut rect = RECT::default();
        // SAFETY: Win32 validates the borrowed handle where required; every output points to an
        // initialized local struct or bounded writable slice that stays live for the synchronous
        // query.
        unsafe {
            GetClientRect(window, &mut rect);
        }
        let Some(surface) = self.surface(screen, rect.right.max(1), rect.bottom.max(1)) else {
            return false;
        };
        surface.draw(frame);
        let source = POINT {
            x: 0,
            y: 0,
        };
        let size = SIZE {
            cx: surface.width,
            cy: surface.height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: The target overlay HWND and selected DIB/DC remain owned on this UI thread; SIZE,
        // POINT and blend parameters are initialized locals valid through the synchronous bitmap
        // upload.
        unsafe {
            UpdateLayeredWindow(
                window,
                std::ptr::null_mut(),
                std::ptr::null(),
                &size,
                surface.dc.0,
                &source,
                0,
                &blend,
                ULW_ALPHA,
            ) != 0
        }
    }
}

/// # Safety
/// dc must remain valid for UI-thread drawing throughout this call, with exclusive access to
/// its current object selections.
pub(super) unsafe fn draw(dc: HDC, rect: RECT, frame: &HudFrame) {
    let width = rect.right;
    let panel_height = rect.bottom;
    let content_y = STAGE_TOP_PADDING + CONTENT_OFFSET_Y;
    // Extra headroom must not enlarge fonts or spread the existing content.
    let height = (panel_height - STAGE_TOP_PADDING).max(1);
    // SAFETY: The caller supplies a live UI-thread drawing DC; created pens, brushes and fonts are
    // scoped here, text buffers remain live, and selected objects are restored before owned objects
    // are deleted.
    let background = GdiObject(unsafe { CreateSolidBrush(rgb([24, 30, 32])) });
    // SAFETY: The caller supplies a live UI-thread drawing DC; created pens, brushes and fonts are
    // scoped here, text buffers remain live, and selected objects are restored before owned objects
    // are deleted.
    unsafe {
        FillRect(dc, &rect, background.0);
        drop(background)
    };
    // SAFETY: The caller supplies a live UI-thread drawing DC; created pens, brushes and fonts are
    // scoped here, text buffers remain live, and selected objects are restored before owned objects
    // are deleted.
    let edge = GdiObject(unsafe { CreatePen(PS_SOLID, 1, rgb(PANEL_EDGE)) });
    let old_pen = edge.select(dc);
    // SAFETY: The caller supplies a live UI-thread drawing DC; created pens, brushes and fonts are
    // scoped here, text buffers remain live, and selected objects are restored before owned objects
    // are deleted.
    let old_brush = unsafe { SelectObject(dc, GetStockObject(NULL_BRUSH)) };
    let c = (height / 8).max(5);
    let points = panel_points(width, panel_height, 1);
    // SAFETY: The caller supplies a live UI-thread drawing DC; created pens, brushes and fonts are
    // scoped here, text buffers remain live, and selected objects are restored before owned objects
    // are deleted.
    unsafe {
        Polygon(dc, points.as_ptr(), points.len() as i32);
        MoveToEx(dc, c + 3, height / 2 - 2 + content_y, std::ptr::null_mut());
        LineTo(dc, width - c - 3, height / 2 - 2 + content_y);
        drop(old_pen);
        SelectObject(dc, old_brush);
        drop(edge);
        SetBkMode(dc, TRANSPARENT as i32)
    };
    let font_name = wide("Oxanium");
    let small = (height as f64 * 0.30).round() as i32;
    let large = (height as f64 * 0.48).round() as i32;
    // SAFETY: The caller supplies a live UI-thread drawing DC; created pens, brushes and fonts are
    // scoped here, text buffers remain live, and selected objects are restored before owned objects
    // are deleted.
    let font = GdiObject(unsafe {
        CreateFontW(
            -small,
            0,
            0,
            0,
            700,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32,
            font_name.as_ptr(),
        )
    });
    let old = font.select(dc);
    // SAFETY: The caller supplies a live UI-thread drawing DC; created pens, brushes and fonts are
    // scoped here, text buffers remain live, and selected objects are restored before owned objects
    // are deleted.
    unsafe { SetTextColor(dc, rgb(frame.colour)) };
    let stage = wide(frame.stage);
    let mut title = RECT {
        left: c + 3,
        top: height / 9 + content_y,
        right: width - c,
        bottom: height / 2 + content_y,
    };
    // SAFETY: The caller supplies a live UI-thread drawing DC; created pens, brushes and fonts are
    // scoped here, text buffers remain live, and selected objects are restored before owned objects
    // are deleted.
    unsafe {
        DrawTextW(
            dc,
            stage.as_ptr(),
            (stage.len() - 1) as i32,
            &mut title,
            DT_LEFT | DT_SINGLELINE | DT_NOPREFIX,
        )
    };
    drop(old);
    drop(font);
    // SAFETY: The caller supplies a live UI-thread drawing DC; created pens, brushes and fonts are
    // scoped here, text buffers remain live, and selected objects are restored before owned objects
    // are deleted.
    let font = GdiObject(unsafe {
        CreateFontW(
            -(height as f64 * 0.22).round() as i32,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32,
            font_name.as_ptr(),
        )
    });
    let old = font.select(dc);
    // SAFETY: The caller supplies a live UI-thread drawing DC; created pens, brushes and fonts are
    // scoped here, text buffers remain live, and selected objects are restored before owned objects
    // are deleted.
    unsafe { SetTextColor(dc, rgb([245, 247, 248])) };
    let label = wide(frame.next_label);
    let mut line = RECT {
        left: c + 3,
        top: height / 2 + content_y,
        right: width / 2 + width / 10,
        bottom: height - c + content_y,
    };
    // SAFETY: The caller supplies a live UI-thread drawing DC; created pens, brushes and fonts are
    // scoped here, text buffers remain live, and selected objects are restored before owned objects
    // are deleted.
    unsafe {
        DrawTextW(
            dc,
            label.as_ptr(),
            (label.len() - 1) as i32,
            &mut line,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
        drop(old);
        drop(font)
    };
    let mut digit_height = large;
    let timer_width = width - c - 3 - width / 2;
    let timer_height = height - c - (height / 2 - 2);
    let text = wide(&frame.countdown);
    let digits = loop {
        // SAFETY: The caller supplies a live UI-thread drawing DC; created pens, brushes and fonts
        // are scoped here, text buffers remain live, and selected objects are restored before owned
        // objects are deleted.
        let font = GdiObject(unsafe {
            CreateFontW(
                -digit_height,
                0,
                0,
                0,
                800,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                DEFAULT_PITCH as u32,
                wide("Oxanium ExtraBold").as_ptr(),
            )
        });
        let old = font.select(dc);
        let mut extent = SIZE::default();
        // SAFETY: The caller supplies a live UI-thread drawing DC; created pens, brushes and fonts
        // are scoped here, text buffers remain live, and selected objects are restored before owned
        // objects are deleted.
        unsafe {
            GetTextExtentPoint32W(dc, text.as_ptr(), (text.len() - 1) as i32, &mut extent);
            drop(old);
        }
        if digit_height <= 8 || extent.cx <= timer_width && extent.cy <= timer_height {
            break font;
        }
        drop(font);
        digit_height -= 1;
    };
    let old = digits.select(dc);
    let mut timer = RECT {
        left: width / 2,
        top: height / 2 - 2 + content_y,
        right: width - c - 3,
        bottom: height - c + content_y,
    };
    // SAFETY: The caller supplies a live UI-thread drawing DC; created pens, brushes and fonts are
    // scoped here, text buffers remain live, and selected objects are restored before owned objects
    // are deleted.
    unsafe {
        DrawTextW(
            dc,
            text.as_ptr(),
            (text.len() - 1) as i32,
            &mut timer,
            DT_RIGHT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
        drop(old);
        drop(digits);
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ScreenDc(HDC);
    impl Drop for ScreenDc {
        fn drop(&mut self) {
            // SAFETY: The HWND is borrowed (or null for the screen); each acquired DC is released
            // with the same target and is not deleted as an owned compatible DC.
            unsafe {
                ReleaseDC(std::ptr::null_mut(), self.0);
            }
        }
    }
    #[test]
    fn reused_and_resized_surfaces_match_fresh_pixels_and_release_gdi_objects() {
        use windows_sys::Win32::System::Threading::{
            GR_GDIOBJECTS, GetCurrentProcess, GetGuiResources,
        };
        let _gdi = crate::fonts::GDI_TEST_LOCK.lock().unwrap();
        let _fonts = crate::fonts::Fonts::load().unwrap();
        // SAFETY: The HWND is borrowed (or null for the screen); each acquired DC is released with
        // the same target and is not deleted as an owned compatible DC.
        let screen = ScreenDc(unsafe { GetDC(std::ptr::null_mut()) });
        assert!(!screen.0.is_null());
        let warm_frame = super::super::preview("Moving");
        let mut warm = RenderSurface::new(screen.0, 220, 84).unwrap();
        warm.draw(&warm_frame);
        drop(warm);
        // SAFETY: The current-process pseudo-handle is borrowed for a scalar resource-count query
        // and must not be closed.
        let before = unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) };
        let mut renderer = LayerRenderer::default();
        for (width, height) in [(220, 84), (300, 100), (220, 84)] {
            let mut handles = None;
            for phase in [
                "waiting",
                "waiting-hours",
                "PreWave",
                "Moving",
                "FadeoutEarly",
                "FadeoutCooling",
                "Fadeout",
                "Growback",
                "unavailable",
            ] {
                let frame = super::super::preview(phase);
                let reused = renderer.surface(screen.0, width, height).unwrap();
                reused.draw(&frame);
                let current = (reused.dc.0, reused._bitmap.0);
                if let Some(previous) = handles {
                    assert_eq!(current, previous);
                }
                handles = Some(current);
                let mut fresh = RenderSurface::new(screen.0, width, height).unwrap();
                fresh.draw(&frame);
                let length = width as usize * height as usize * 4;
                // SAFETY: The owned DIB exposes initialized width * height * 4 bytes; its bitmap
                // remains selected and alive through this UI-thread-only slice access. GdiFlush
                // finishes native writes first.
                let a = unsafe { std::slice::from_raw_parts(reused.pixels.as_ptr(), length) };
                // SAFETY: The owned DIB exposes initialized width * height * 4 bytes; its bitmap
                // remains selected and alive through this UI-thread-only slice access. GdiFlush
                // finishes native writes first.
                let b = unsafe { std::slice::from_raw_parts(fresh.pixels.as_ptr(), length) };
                assert_eq!(a, b, "{phase} at {width}x{height}");
            }
        }
        drop(renderer);
        // SAFETY: The current-process pseudo-handle is borrowed for a scalar resource-count query
        // and must not be closed.
        let after = unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) };
        assert_eq!(after, before);
    }

    #[test]
    fn game_panel_mask_keeps_square_corners_step_and_translucent_background() {
        let mut pixels = [32u8, 30, 24, 0].repeat(20 * 20);
        let text = (10 * 20 + 10) * 4;
        pixels[text..text + 4].copy_from_slice(&[248, 247, 245, 0]);
        layer_alpha(&mut pixels, 20, 20);
        // Upper-left and lower-left corners remain square; the top step
        // and lower-right cut are transparent outside the frame.
        assert_eq!(&pixels[..4], &[29, 27, 22, 230]);
        assert_eq!(&pixels[19 * 4..20 * 4], &[0, 0, 0, 0]);
        assert_eq!(&pixels[399 * 4..400 * 4], &[0, 0, 0, 0]);
        assert!(panel_contains(0, 19, 20, 20));
        assert!(panel_contains(19, 5, 20, 20));
        assert!(!panel_contains(19, 4, 20, 20));
        assert_eq!(&pixels[text..text + 4], &[248, 247, 245, 255]);
        let background = (10 * 20 + 8) * 4;
        assert_eq!(&pixels[background..background + 4], &[29, 27, 22, 230]);
        assert!(pixels.as_chunks::<4>().0.iter().all(|p| p[..3].iter().all(|c| *c <= p[3])));
    }
}
