//! Shared status artwork for native controls and the informational tray-menu row.
use crate::{
    connection::Connection,
    desktop::{panel, wide},
};
use std::{mem::size_of, ptr::null_mut, rc::Rc};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW, MSAA_MENU_SIG, MSAAMENUINFO},
        Controls::*,
        HiDpi::*,
        WindowsAndMessaging::*,
    },
};

pub fn colour(rgb: [u8; 3]) -> u32 {
    u32::from(rgb[0]) | u32::from(rgb[1]) << 8 | u32::from(rgb[2]) << 16
}
fn dot_diameter(dc: HDC, dpi: u32) -> i32 {
    let mut metrics = TEXTMETRICW::default();
    // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match their
    // lengths. Owned GDI objects are restored/deselected before deletion; stock/system objects
    // remain borrowed.
    if unsafe { GetTextMetricsW(dc, &mut metrics) } != 0 {
        metrics.tmHeight
    } else {
        (14 * dpi as i32 + 48) / 96
    }
}
pub fn draw_dot(dc: HDC, rect: RECT, rgb: [u8; 3], dpi: u32, background: u32) {
    let diameter = dot_diameter(dc, dpi).min(rect.right - rect.left).min(rect.bottom - rect.top);
    let x = rect.left + (rect.right - rect.left - diameter) / 2;
    let y = rect.top + (rect.bottom - rect.top - diameter) / 2;
    if diameter <= 0 {
        return;
    }
    let pixels = circle_pixels(diameter, rgb, background);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: diameter,
            biHeight: -diameter,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match their
    // lengths. Owned GDI objects are restored/deselected before deletion; stock/system objects
    // remain borrowed.
    unsafe {
        SetDIBitsToDevice(
            dc,
            x,
            y,
            diameter as u32,
            diameter as u32,
            0,
            0,
            0,
            diameter as u32,
            pixels.as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
        );
    }
}
fn circle_pixels(diameter: i32, foreground: [u8; 3], background: u32) -> Vec<u32> {
    let background = [background as u8, (background >> 8) as u8, (background >> 16) as u8];
    let radius = diameter as f64 / 2.0;
    let mut pixels = Vec::with_capacity((diameter * diameter) as usize);
    for y in 0..diameter {
        for x in 0..diameter {
            // Subpixel coverage smooths the edge while retaining a filled, circular centre.
            let mut covered = 0u32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let dx = x as f64 + (sx as f64 + 0.5) / 4.0 - radius;
                    let dy = y as f64 + (sy as f64 + 0.5) / 4.0 - radius;
                    covered += u32::from(dx * dx + dy * dy <= radius * radius);
                }
            }
            let rgb: [u32; 3] = std::array::from_fn(|channel| {
                (u32::from(foreground[channel]) * covered
                    + u32::from(background[channel]) * (16 - covered)
                    + 8)
                    / 16
            });
            pixels.push(rgb[0] << 16 | rgb[1] << 8 | rgb[2]);
        }
    }
    pixels
}
pub struct MenuEntry<'a> {
    pub id: usize,
    pub label: &'a str,
    pub disabled: bool,
    pub divider_after: bool,
}

struct MenuStyle {
    dpi: u32,
    dark: bool,
    font: HFONT,
    owned_font: bool,
}

impl MenuStyle {
    fn new(window: HWND) -> Self {
        let mut contrast = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        // SAFETY: The queries write initialized local buffers. Any created font is owned until
        // the last popup row releases this style, and stock fallback fonts remain borrowed.
        unsafe {
            let dpi = GetDpiForWindow(window).max(96);
            let dark = SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                contrast.cbSize,
                (&raw mut contrast).cast(),
                0,
            ) != 0
                && contrast.dwFlags & HCF_HIGHCONTRASTON == 0;
            let font = if dark {
                let family = wide(panel::FONT_FAMILY);
                CreateFontW(
                    -((14 * dpi as i32 + 48) / 96),
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    0,
                    0,
                    ANTIALIASED_QUALITY as u32,
                    0,
                    family.as_ptr(),
                )
            } else if SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS,
                metrics.cbSize,
                (&raw mut metrics).cast(),
                0,
                dpi,
            ) != 0
            {
                CreateFontIndirectW(&metrics.lfMenuFont)
            } else {
                null_mut()
            };
            Self {
                dpi,
                dark,
                owned_font: !font.is_null(),
                font: if font.is_null() {
                    GetStockObject(DEFAULT_GUI_FONT)
                } else {
                    font
                },
            }
        }
    }

    fn px(&self, logical: i32) -> i32 {
        (logical * self.dpi as i32 + 48) / 96
    }
}

impl Drop for MenuStyle {
    fn drop(&mut self) {
        if self.owned_font {
            // SAFETY: The font was created by this style and every draw has deselected it.
            unsafe { DeleteObject(self.font) };
        }
    }
}

#[repr(C)]
struct MenuRow {
    // Windows accessibility reads this prefix from owner-drawn menu item data.
    accessibility: MSAAMENUINFO,
    text: Vec<u16>,
    style: Rc<MenuStyle>,
    id: usize,
    rgb: Option<[u8; 3]>,
    disabled: bool,
    divider_after: bool,
    width: u32,
    height: u32,
}

impl MenuRow {
    fn new(window: HWND, style: Rc<MenuStyle>, entry: MenuEntry<'_>, rgb: Option<[u8; 3]>) -> Self {
        let text = wide(entry.label);
        let mut extent = SIZE::default();
        // SAFETY: The window and UTF-16 label are borrowed synchronously. The row borrows
        // the shared font through its retained style and restores the DC before releasing it.
        unsafe {
            let dc = GetDC(window);
            if !dc.is_null() {
                let old = SelectObject(dc, style.font);
                GetTextExtentPoint32W(dc, text.as_ptr(), (text.len() - 1) as i32, &mut extent);
                SelectObject(dc, old);
                ReleaseDC(window, dc);
            }
        }
        let width = (extent.cx + extent.cy + style.px(38)).max(style.px(196)) as u32;
        let height = (extent.cy.max(style.px(14))
            + style.px(if rgb.is_some() {
                18
            } else {
                12
            })) as u32;
        Self {
            accessibility: MSAAMENUINFO {
                dwMSAASignature: MSAA_MENU_SIG as u32,
                cchWText: (text.len() - 1) as u32,
                pszWText: text.as_ptr().cast_mut(),
            },
            text,
            style,
            id: entry.id,
            rgb,
            disabled: entry.disabled,
            divider_after: entry.divider_after,
            width,
            height,
        }
    }

    fn append(&self, menu: HMENU) -> bool {
        let flags = MF_OWNERDRAW
            | if self.disabled {
                MF_GRAYED
            } else {
                0
            };
        // SAFETY: The popup is destroyed before the retained item vector or its strings are freed.
        unsafe { AppendMenuW(menu, flags, self.id, (self as *const Self).cast()) != 0 }
    }

    fn draw(&self, item: &DRAWITEMSTRUCT) {
        let dc = item.hDC;
        let mut rect = item.rcItem;
        let selected = !self.disabled && item.itemState & ODS_SELECTED != 0;
        let header = self.rgb.is_some();
        // SAFETY: The callback lends its drawing DC, and the font and label are retained by
        // the row. Restore the selected objects and colours before returning.
        unsafe {
            let saved = SaveDC(dc);
            if saved == 0 {
                return;
            }
            let (surface, ink, rule) = if self.style.dark {
                let surface = if header {
                    panel::FRAME
                } else {
                    panel::BODY
                };
                let ink = if self.disabled {
                    panel::MUTED
                } else {
                    panel::INK
                };
                (surface, ink, panel::RULE)
            } else {
                (
                    GetSysColor(if selected {
                        COLOR_HIGHLIGHT
                    } else {
                        COLOR_MENU
                    }),
                    GetSysColor(if self.disabled {
                        COLOR_GRAYTEXT
                    } else if selected {
                        COLOR_HIGHLIGHTTEXT
                    } else {
                        COLOR_MENUTEXT
                    }),
                    GetSysColor(COLOR_3DSHADOW),
                )
            };
            panel::fill(dc, &rect, surface);
            if selected && self.style.dark {
                let inset = self.style.px(6);
                let vertical = self.style.px(2);
                let selection = RECT {
                    left: rect.left + inset,
                    right: rect.right - inset,
                    top: rect.top + vertical,
                    bottom: rect.bottom - vertical,
                };
                panel::fill(dc, &selection, panel::ACTIVE_ROW);
                SetDCBrushColor(dc, panel::RULE);
                FrameRect(dc, &selection, GetStockObject(DC_BRUSH) as HBRUSH);
                panel::fill(
                    dc,
                    &RECT {
                        right: selection.left + self.style.px(2),
                        ..selection
                    },
                    panel::CYAN,
                );
            }
            if self.divider_after {
                let inset = self.style.px(10);
                panel::fill(
                    dc,
                    &RECT {
                        left: rect.left + inset,
                        right: rect.right - inset,
                        top: rect.bottom - 1,
                        ..rect
                    },
                    rule,
                );
            }
            SelectObject(dc, self.style.font);
            rect.left += self.style.px(14);
            rect.right -= self.style.px(14);
            if let Some(rgb) = self.rgb {
                let diameter = dot_diameter(dc, self.style.dpi).min(self.style.px(13));
                let dot = RECT {
                    right: rect.left + diameter,
                    ..rect
                };
                draw_dot(dc, dot, rgb, self.style.dpi, surface);
                rect.left += diameter + self.style.px(10);
            }
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, ink);
            DrawTextW(
                dc,
                self.text.as_ptr(),
                (self.text.len() - 1) as i32,
                &mut rect,
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
            RestoreDC(dc, saved);
        }
    }
}

pub struct TrayMenu {
    menu: HMENU,
    rows: Vec<MenuRow>,
    brush: HBRUSH,
}

impl TrayMenu {
    pub fn new(
        window: HWND,
        connection: &Connection,
        starting: bool,
        entries: Vec<MenuEntry<'_>>,
    ) -> Option<Self> {
        let style = Rc::new(MenuStyle::new(window));
        let header = MenuEntry {
            id: 0,
            label: if starting {
                "Starting StarRupture…"
            } else {
                connection.label()
            },
            disabled: true,
            divider_after: true,
        };
        let rgb = if starting {
            [0xa7, 0x66, 0x04]
        } else {
            connection.indicator_colour()
        };
        let mut rows = Vec::with_capacity(1 + entries.len());
        rows.push(MenuRow::new(window, style.clone(), header, Some(rgb)));
        rows.extend(
            entries.into_iter().map(|entry| MenuRow::new(window, style.clone(), entry, None)),
        );
        // SAFETY: The returned owner retains all rows and menu background for native painting.
        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            return None;
        }
        let mut popup = Self {
            menu,
            rows,
            brush: null_mut(),
        };
        if style.dark {
            // SAFETY: The popup owns the brush until after DestroyMenu. SetMenuInfo reads
            // the initialized structure synchronously.
            unsafe {
                popup.brush = CreateSolidBrush(panel::BODY);
                if !popup.brush.is_null() {
                    SetMenuInfo(
                        menu,
                        &MENUINFO {
                            cbSize: size_of::<MENUINFO>() as u32,
                            fMask: MIM_BACKGROUND,
                            hbrBack: popup.brush,
                            ..Default::default()
                        },
                    );
                }
            }
        }
        popup.rows.iter().all(|row| row.append(menu)).then_some(popup)
    }

    pub fn handle(&self) -> HMENU {
        self.menu
    }
}

impl Drop for TrayMenu {
    fn drop(&mut self) {
        // SAFETY: The popup and its optional brush belong to this owner. Destroy the native
        // menu while its row data and background brush are still alive.
        unsafe {
            DestroyMenu(self.menu);
            if !self.brush.is_null() {
                DeleteObject(self.brush);
            }
        }
    }
}
/// Called only by the owning HUD window for its own owner-drawn menu row.
///
/// # Safety
/// `l` must point to the native structure for this message. Its item data must
/// reference a live `MenuRow` until the popup menu has been destroyed.
pub unsafe fn menu_message(message: u32, l: isize) -> Option<isize> {
    match message {
        WM_MEASUREITEM if l != 0 => {
            // SAFETY: This owner-draw message supplies the matching live native structure; the
            // callback only borrows it for the duration of message handling.
            let item = unsafe { &mut *(l as *mut MEASUREITEMSTRUCT) };
            if item.CtlType != ODT_MENU || item.itemData == 0 {
                return None;
            }
            // SAFETY: The owner-drawn menu row stores a pointer to the live MenuRow; the popup
            // is destroyed before its owner drops the header.
            let header = unsafe { &*(item.itemData as *const MenuRow) };
            item.itemWidth = header.width;
            item.itemHeight = header.height;
            Some(1)
        }
        WM_DRAWITEM if l != 0 => {
            // SAFETY: This owner-draw message supplies the matching live native structure; the
            // callback only borrows it for the duration of message handling.
            let item = unsafe { &*(l as *const DRAWITEMSTRUCT) };
            if item.CtlType != ODT_MENU || item.itemData == 0 {
                return None;
            }
            // SAFETY: The owner-drawn menu row stores a pointer to the live MenuRow; the popup
            // is destroyed before its owner drops the header.
            unsafe { &*(item.itemData as *const MenuRow) }.draw(item);
            Some(1)
        }
        _ => None,
    }
}

/// Verifies native menu ownership, sizing and coloured pixels without opening a popup.
pub fn self_test(window: HWND, directory: &std::path::Path) -> anyhow::Result<()> {
    use anyhow::ensure;
    struct Surface {
        dc: HDC,
        bitmap: HBITMAP,
        old: HGDIOBJ,
    }
    impl Drop for Surface {
        fn drop(&mut self) {
            // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match
            // their lengths. Owned GDI objects are restored/deselected before deletion;
            // stock/system objects remain borrowed.
            unsafe {
                if !self.old.is_null() {
                    SelectObject(self.dc, self.old);
                }
                if !self.bitmap.is_null() {
                    DeleteObject(self.bitmap);
                }
                DeleteDC(self.dc);
            }
        }
    }
    let mut connected = Connection::default();
    connected.update(crate::connection::GameStatus::Running {
        pid: 123,
        creation_ticks: 456,
        details: Default::default(),
        executable: "Game.exe".into(),
        supported: true,
    });
    connected.ready(123);
    let mut waiting = Connection::default();
    waiting.update(crate::connection::GameStatus::Waiting);
    let mut unsupported = Connection::default();
    unsupported.update(crate::connection::GameStatus::Running {
        pid: 123,
        creation_ticks: 456,
        details: Default::default(),
        executable: "Game.exe".into(),
        supported: false,
    });
    for (connection, starting, expected) in [
        (&connected, false, [0x16, 0x83, 0x4a]),
        (&waiting, false, [0x85, 0x8e, 0x9a]),
        (&unsupported, false, [0xa7, 0x66, 0x04]),
        (&waiting, true, [0xa7, 0x66, 0x04]),
    ] {
        let menu = TrayMenu::new(window, connection, starting, Vec::new())
            .ok_or_else(|| anyhow::anyhow!("No menu fixture"))?;
        let header = &menu.rows[0];
        let mut info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_DATA | MIIM_FTYPE,
            ..Default::default()
        };
        ensure!(
            // SAFETY: The popup/menu header are retained by this UI-thread owner; text and
            // MENUITEMINFO buffers are initialized and live through each call, and the menu is
            // destroyed before its item-data owner.
            unsafe { GetMenuItemInfoW(menu.handle(), 0, 1, &mut info) } != 0,
            "Menu status row missing"
        );
        ensure!(info.fType & MFT_OWNERDRAW != 0, "Status row lost custom drawing");
        // SAFETY: The fixture retains its MenuRow, whose repr(C) accessibility header is the
        // menu item data pointer returned by GetMenuItemInfoW.
        let accessible = unsafe { &*(info.dwItemData as *const MSAAMENUINFO) };
        ensure!(
            accessible.dwMSAASignature == MSAA_MENU_SIG as u32,
            "Menu status accessibility metadata missing"
        );
        ensure!(
            // SAFETY: The fixture owns the live MenuRow and its UTF-16 title; the accessibility
            // pointer and length refer to that retained title for this synchronous read.
            unsafe {
                std::slice::from_raw_parts(accessible.pszWText, accessible.cchWText as usize)
            } == &header.text[..header.text.len() - 1],
            "Accessible menu status does not match the visible label"
        );
        let mut measure = MEASUREITEMSTRUCT {
            CtlType: ODT_MENU,
            itemData: info.dwItemData,
            ..Default::default()
        };
        ensure!(
            // SAFETY: The message uses a live native menu structure and item data backed by the
            // retained MenuRow; the synchronous handler does not retain either pointer.
            unsafe {
                menu_message(WM_MEASUREITEM, (&mut measure as *mut MEASUREITEMSTRUCT) as isize)
            } == Some(1),
            "Menu status measurement failed"
        );
        ensure!(measure.itemWidth > 32 && measure.itemHeight > 8, "Menu status row is too small");
        // SAFETY: The HWND is borrowed (or null for the screen); each acquired DC is released with
        // the same target and is not deleted as an owned compatible DC.
        let source = unsafe { GetDC(window) };
        // SAFETY: Win32 accepts the borrowed source DC or null; the returned compatible DC is owned
        // here and is released with DeleteDC after selected objects are restored.
        let dc = unsafe { CreateCompatibleDC(source) };
        // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match their
        // lengths. Owned GDI objects are restored/deselected before deletion; stock/system objects
        // remain borrowed.
        let bitmap = unsafe {
            CreateCompatibleBitmap(source, measure.itemWidth as i32, measure.itemHeight as i32)
        };
        // SAFETY: The HWND is borrowed (or null for the screen); each acquired DC is released with
        // the same target and is not deleted as an owned compatible DC.
        unsafe {
            ReleaseDC(window, source);
        }
        let mut surface = Surface {
            dc,
            bitmap,
            old: std::ptr::null_mut(),
        };
        ensure!(!dc.is_null() && !bitmap.is_null(), "No menu status drawing surface");
        // SAFETY: The drawing DC is live on this UI thread; local text/geometry buffers match their
        // lengths. Owned GDI objects are restored/deselected before deletion; stock/system objects
        // remain borrowed.
        surface.old = unsafe { SelectObject(dc, bitmap) };
        let item = DRAWITEMSTRUCT {
            CtlType: ODT_MENU,
            itemData: info.dwItemData,
            hDC: dc,
            rcItem: RECT {
                left: 0,
                top: 0,
                right: measure.itemWidth as i32,
                bottom: measure.itemHeight as i32,
            },
            ..Default::default()
        };
        ensure!(
            // SAFETY: The message uses a live native menu structure and item data backed by the
            // retained MenuRow; the synchronous handler does not retain either pointer.
            unsafe { menu_message(WM_DRAWITEM, (&item as *const DRAWITEMSTRUCT) as isize) }
                == Some(1),
            "Menu status drawing failed"
        );
        let x = header.style.px(14) + header.style.px(13) / 2;
        ensure!(
            // SAFETY: These Win32 queries use scalar values or borrowed handles, validate native
            // handle identity themselves, and neither dereference Rust memory nor transfer
            // ownership.
            unsafe { GetPixel(dc, x, measure.itemHeight as i32 / 2) } == colour(expected),
            "Menu status dot has the wrong colour"
        );
    }
    let menu = TrayMenu::new(
        window,
        &waiting,
        false,
        vec![
            MenuEntry {
                id: 5,
                label: "Start StarRupture",
                disabled: false,
                divider_after: true,
            },
            MenuEntry {
                id: 6,
                label: "Settings…",
                disabled: false,
                divider_after: false,
            },
            MenuEntry {
                id: 7,
                label: "About…",
                disabled: false,
                divider_after: true,
            },
            MenuEntry {
                id: 8,
                label: "Save diagnostics…",
                disabled: true,
                divider_after: true,
            },
            MenuEntry {
                id: 4,
                label: "Exit",
                disabled: false,
                divider_after: false,
            },
        ],
    )
    .ok_or_else(|| anyhow::anyhow!("No tray menu fixture"))?;
    let width = menu.rows.iter().map(|row| row.width as i32).max().unwrap_or(1);
    let height = menu.rows.iter().map(|row| row.height as i32).sum();
    crate::dialogs::capture_paint(width, height, &directory.join("tray-menu.bmp"), |dc| {
        let mut top = 0;
        for row in &menu.rows {
            let bottom = top + row.height as i32;
            let item = DRAWITEMSTRUCT {
                CtlType: ODT_MENU,
                itemID: row.id as u32,
                itemState: if row.id == 6 {
                    ODS_SELECTED
                } else {
                    0
                },
                itemData: (row as *const MenuRow) as usize,
                hDC: dc,
                rcItem: RECT {
                    left: 0,
                    top,
                    right: width,
                    bottom,
                },
                ..Default::default()
            };
            // SAFETY: The same callback used by the popup borrows this row and live capture DC.
            unsafe { menu_message(WM_DRAWITEM, (&raw const item) as isize) };
            top = bottom;
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn circle_has_symmetric_smooth_edges_and_a_solid_centre_at_multiple_dpis() {
        for diameter in [8, 12, 15, 16, 24] {
            let pixels = circle_pixels(diameter, [0x16, 0x83, 0x4a], 0xffffff);
            let side = diameter as usize;
            assert_eq!(pixels[side / 2 * side + side / 2], 0x16834a);
            assert_eq!(pixels[0], 0xffffff);
            assert!(pixels.iter().any(|pixel| *pixel != 0xffffff && *pixel != 0x16834a));
            for y in 0..side {
                for x in 0..side {
                    assert_eq!(pixels[y * side + x], pixels[y * side + side - 1 - x]);
                    assert_eq!(pixels[y * side + x], pixels[(side - 1 - y) * side + x]);
                }
            }
        }
    }
}
