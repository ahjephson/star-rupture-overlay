//! Paint for the Settings dialog. The native controls own values, input, and accessibility.
use super::{
    ABOUT, ABOUT_FOOTER, ABOUT_PATH, BASE_ATTACK_PAGE, CAVE_TOGGLE, LAYOUT_CHOICE, LAYOUT_UNDO,
    MessageKind, NOTICES, NOTICES_DEPENDENCIES, NOTICES_FONT, NOTICES_FOOTER, PREFERENCES_WARNING,
    PREFERENCES_WARNING_COPY, PREFERENCES_WARNING_DETAIL, PREFERENCES_WARNING_FEEDBACK,
    PREFERENCES_WARNING_FOOTER, REMEMBER_GUEST_PINS, SETTINGS_CLOSE, SETTINGS_FOOTER,
    SETTINGS_GROUPS, SETTINGS_ICON, SETTINGS_MESSAGE, SETTINGS_NAV, SETTINGS_PAGES,
    WAVE_SELECT_ALL, WAVE_STAGE_FIELDS, ZIPLINE_HIGHLIGHT, ZIPLINE_PILLAR, ZIPLINE_ROUTES, updates,
};
use crate::{
    desktop::{
        self,
        panel::{
            self, ACTIVE_ROW, AMBER, BODY, CYAN, EDGE, FRAME, INK, MUTED, OUTSIDE, RULE, fill,
            polygon, rgb,
        },
    },
    preferences,
};
use std::{cell::Cell, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        Controls::*,
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{GetFocus, IsWindowEnabled},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

pub(super) const HEADER_BOTTOM: i32 = 37;
const TITLE_STEP: i32 = 15;
const SIDEBAR_INSET: i32 = 4;
const FIELD: COLORREF = rgb(27, 37, 46);
const DISABLED: COLORREF = rgb(127, 141, 154);
const CONFIRMATION: COLORREF = rgb(131, 221, 153);
const ERROR: COLORREF = rgb(255, 131, 131);
const PRESSED_AMBER: COLORREF = rgb(234, 159, 68);

const TOGGLES: &[i32] = &[
    110,
    150,
    157,
    REMEMBER_GUEST_PINS,
    174,
    180,
    181,
    187,
    191,
    205,
    216,
    221,
    223,
    CAVE_TOGGLE,
    ZIPLINE_ROUTES,
    ZIPLINE_HIGHLIGHT,
    224,
    225,
    226,
    195,
    196,
    197,
    198,
    199,
    200,
    201,
    202,
    209,
    210,
    ZIPLINE_PILLAR,
    212,
    updates::ON_STARTUP,
    updates::DAILY,
];
const COMBOS: &[i32] = &[111, 153, 156, 193, 204, 207, 220, LAYOUT_CHOICE];
const NUMBER_FIELDS: &[i32] = &[183, 185, 215, 218];
const NOTICES_BUTTONS: &[i32] = &[NOTICES_DEPENDENCIES, NOTICES_FONT, IDCANCEL, SETTINGS_CLOSE];
const ABOUT_BUTTONS: &[i32] = &[125, 126, 127, 128, 146, IDCANCEL, SETTINGS_CLOSE];

pub(super) fn is_combo(id: i32) -> bool {
    COMBOS.contains(&id)
}

pub(super) fn measure_combo(window: HWND, item: &mut MEASUREITEMSTRUCT) {
    // SAFETY: The DPI query only takes the borrowed Settings HWND.
    let dpi = unsafe { GetDpiForWindow(window) }.max(96);
    item.itemHeight = (22 * dpi + 48) / 96;
}

pub(super) struct Style {
    kind: u16,
    dark: Cell<bool>,
    region_size: Cell<Option<[i32; 2]>>,
    body: HBRUSH,
    frame: HBRUSH,
    field: HBRUSH,
}

impl Style {
    pub(super) fn new(kind: u16) -> Self {
        // SAFETY: These scalar colour calls allocate GDI brushes owned by this style.
        unsafe {
            Self {
                kind,
                dark: Cell::new(false),
                region_size: Cell::new(None),
                body: CreateSolidBrush(BODY),
                frame: CreateSolidBrush(FRAME),
                field: CreateSolidBrush(FIELD),
            }
        }
    }

    pub(super) fn install(&self, window: HWND) {
        let settings = self.kind == super::SETTINGS;
        for id in TOGGLES
            .iter()
            .chain(COMBOS)
            .chain(NUMBER_FIELDS)
            .copied()
            .chain([
                151,
                189,
                113,
                IDCANCEL,
                IDOK,
                LAYOUT_UNDO,
                SETTINGS_CLOSE,
                updates::CHECK,
                updates::RELEASE,
            ])
            .filter(|_| settings)
            .chain(ABOUT_BUTTONS.iter().copied().chain([ABOUT_PATH]).filter(|_| self.kind == ABOUT))
            .chain(NOTICES_BUTTONS.iter().copied().filter(|_| self.kind == NOTICES))
            .chain(
                [IDCANCEL, SETTINGS_CLOSE, PREFERENCES_WARNING_COPY]
                    .into_iter()
                    .filter(|_| self.kind == PREFERENCES_WARNING),
            )
        {
            // SAFETY: Settings owns these child HWNDs on its UI thread. The boxed dialog state
            // keeps this style live until the dialog and its child subclasses are destroyed.
            unsafe {
                SetWindowSubclass(
                    GetDlgItem(window, id),
                    Some(control_proc),
                    id as usize,
                    std::ptr::from_ref(self) as usize,
                );
            }
        }
        if !settings {
            self.refresh(window);
            return;
        }
        // SAFETY: The slider-independent combo boxes and their item heights are owned by Settings.
        // Each message only sends a pixel height. The native list continues to own its items.
        unsafe {
            let dpi = GetDpiForWindow(window).max(96);
            for &id in COMBOS {
                let combo = GetDlgItem(window, id);
                SendMessageW(combo, CB_SETITEMHEIGHT, 0, ((22 * dpi + 48) / 96) as isize);
                SendMessageW(combo, CB_SETITEMHEIGHT, usize::MAX, ((18 * dpi + 48) / 96) as isize);
            }
        }
        // SAFETY: The sidebar belongs to this dialog. The subclass stores no borrowed state.
        unsafe { SetWindowSubclass(GetDlgItem(window, SETTINGS_NAV), Some(navigation_proc), 0, 0) };
        self.refresh(window);
    }

    pub(super) fn draw_combo_item(&self, item: &DRAWITEMSTRUCT) {
        let dc = item.hDC;
        let selected = item.itemState & ODS_SELECTED != 0;
        let disabled = item.itemState & (ODS_DISABLED | ODS_GRAYED) != 0;
        let mut label = [0u16; 256];
        // SAFETY: The synchronous owner-draw callback lends the combo and its drawing DC.
        // The drawing state is restored before handing it back to the native control.
        unsafe {
            let saved = SaveDC(dc);
            if saved == 0 {
                return;
            }
            if item.itemID != u32::MAX {
                combo_label(item.hwndItem, item.itemID as usize, &mut label);
            }
            let font = SendMessageW(item.hwndItem, WM_GETFONT, 0, 0) as HFONT;
            if !font.is_null() {
                SelectObject(dc, font as HGDIOBJ);
            }
            let colours = if self.dark.get() {
                (
                    if selected {
                        ACTIVE_ROW
                    } else {
                        FIELD
                    },
                    if disabled {
                        DISABLED
                    } else {
                        INK
                    },
                )
            } else if selected {
                (GetSysColor(COLOR_HIGHLIGHT), GetSysColor(COLOR_HIGHLIGHTTEXT))
            } else {
                (
                    GetSysColor(COLOR_WINDOW),
                    GetSysColor(if disabled {
                        COLOR_GRAYTEXT
                    } else {
                        COLOR_WINDOWTEXT
                    }),
                )
            };
            fill(dc, &item.rcItem, colours.0);
            if self.dark.get() && selected && item.itemState & ODS_COMBOBOXEDIT == 0 {
                fill(
                    dc,
                    &RECT {
                        right: item.rcItem.left + 3,
                        ..item.rcItem
                    },
                    CYAN,
                );
            }
            draw_text(
                dc,
                &label,
                RECT {
                    left: item.rcItem.left + 7,
                    right: item.rcItem.right - 4,
                    ..item.rcItem
                },
                colours.1,
                DT_NOPREFIX,
            );
            if item.itemState & (ODS_FOCUS | ODS_NOFOCUSRECT) == ODS_FOCUS {
                if self.dark.get() {
                    outline(dc, item.rcItem, CYAN);
                } else {
                    DrawFocusRect(dc, &item.rcItem);
                }
            }
            RestoreDC(dc, saved);
        }
    }

    pub(super) fn refresh(&self, window: HWND) {
        let mut contrast = HIGHCONTRASTW {
            cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        // SAFETY: The query writes only the initialized buffer for the duration of this call.
        let known = unsafe {
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                contrast.cbSize,
                (&raw mut contrast).cast(),
                0,
            )
        } != 0;
        let dark = known
            && contrast.dwFlags & HCF_HIGHCONTRASTON == 0
            && !self.body.is_null()
            && !self.frame.is_null()
            && !self.field.is_null();
        self.dark.set(dark);
        self.update_region(window);
        // SAFETY: The Settings list view is owned by this window and receives scalar colours.
        unsafe {
            if self.kind == super::SETTINGS {
                let navigation = GetDlgItem(window, SETTINGS_NAV);
                let surface = if dark {
                    FRAME
                } else {
                    GetSysColor(COLOR_3DFACE)
                } as isize;
                let text = if dark {
                    INK
                } else {
                    GetSysColor(COLOR_WINDOWTEXT)
                } as isize;
                SendMessageW(navigation, LVM_SETBKCOLOR, 0, surface);
                SendMessageW(navigation, LVM_SETTEXTBKCOLOR, 0, surface);
                SendMessageW(navigation, LVM_SETTEXTCOLOR, 0, text);
            }
            let margin = if dark {
                (7 * GetDpiForWindow(window).max(96) + 48) / 96
            } else {
                0
            };
            let fields: &[i32] = match self.kind {
                ABOUT => &[ABOUT_PATH],
                NOTICES | PREFERENCES_WARNING => &[],
                _ => NUMBER_FIELDS,
            };
            for &id in fields {
                let field = GetDlgItem(window, id);
                let style = GetWindowLongW(field, GWL_STYLE) as u32;
                let border = if dark {
                    style & !WS_BORDER
                } else {
                    style | WS_BORDER
                };
                if style != border {
                    SetWindowLongW(field, GWL_STYLE, border as i32);
                }
                SendMessageW(
                    field,
                    EM_SETMARGINS,
                    (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize,
                    (margin | margin << 16) as isize,
                );
                SetWindowPos(
                    field,
                    null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED,
                );
            }
            RedrawWindow(
                window,
                null_mut(),
                null_mut(),
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
            );
        }
        if self.kind == NOTICES {
            super::notices_scroll::layout(window, dark);
        }
    }

    pub(super) fn is_dark(&self) -> bool {
        self.dark.get()
    }

    pub(super) fn update_region(&self, window: HWND) {
        if !self.dark.get() {
            if self.region_size.get().is_some() {
                // SAFETY: A null region restores the rectangular window on its owning UI thread.
                if unsafe { SetWindowRgn(window, null_mut(), 1) } != 0 {
                    self.region_size.set(None);
                }
            }
            return;
        }
        let mut bounds = RECT::default();
        // SAFETY: The live borderless Settings window writes the initialized client bounds.
        if unsafe { GetClientRect(window, &mut bounds) } == 0
            || bounds.right < 100
            || bounds.bottom < 100
        {
            return;
        }
        let size = [bounds.right, bounds.bottom];
        if self.region_size.get() == Some(size) {
            return;
        }
        // SetWindowRgn can synchronously send position messages. Publish the dimensions first.
        let previous = self.region_size.replace(Some(size));
        let points = frame_points(window, size, self.kind);
        // SAFETY: The polygon points are initialized. Windows takes the region on success.
        // On failure this code still owns and destroys the region.
        unsafe {
            let region = CreatePolygonRgn(points.as_ptr(), points.len() as i32, WINDING);
            if region.is_null() || SetWindowRgn(window, region, 1) == 0 {
                self.region_size.set(previous);
                if !region.is_null() {
                    DeleteObject(region);
                }
            }
        }
    }

    pub(super) fn control_colour(
        &self,
        message: u32,
        dc: HDC,
        control: HWND,
        message_kind: MessageKind,
    ) -> HBRUSH {
        if !self.dark.get() {
            return null_mut();
        }
        // SAFETY: The colour notification supplies its borrowed HDC and child control HWND.
        unsafe {
            let id = GetDlgCtrlID(control);
            let (brush, background) = match message {
                WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => (self.field, FIELD),
                _ if matches!(id, 183 | 185 | 215 | 218 | ABOUT_PATH) => (self.field, FIELD),
                _ if matches!(
                    id,
                    140 | SETTINGS_ICON
                        | SETTINGS_CLOSE
                        | SETTINGS_MESSAGE
                        | PREFERENCES_WARNING_FEEDBACK
                ) =>
                {
                    (self.frame, FRAME)
                }
                _ => (self.body, BODY),
            };
            let ink = if IsWindowEnabled(control) == 0 {
                DISABLED
            } else if self.kind == PREFERENCES_WARNING && id == PREFERENCES_WARNING_DETAIL {
                ERROR
            } else if matches!(id, SETTINGS_MESSAGE | PREFERENCES_WARNING_FEEDBACK) {
                match message_kind {
                    MessageKind::Confirmation => CONFIRMATION,
                    MessageKind::Error => ERROR,
                }
            } else if matches!(id, 120 | 122 | 129 | 161 | 165 | 171 | 186 | 190 | 222) {
                MUTED
            } else {
                INK
            };
            SetBkColor(dc, background);
            SetTextColor(dc, ink);
            brush
        }
    }

    pub(super) fn background(&self, window: HWND, dc: HDC, page: usize) -> bool {
        if !self.dark.get() {
            return false;
        }
        let mut client = RECT::default();
        let has_sidebar = self.kind == super::SETTINGS;
        let mut pane = RECT {
            left: if has_sidebar {
                123
            } else {
                1
            },
            top: HEADER_BOTTOM,
            right: 421,
            bottom: match self.kind {
                ABOUT => ABOUT_FOOTER,
                NOTICES => NOTICES_FOOTER,
                PREFERENCES_WARNING => PREFERENCES_WARNING_FOOTER,
                _ => SETTINGS_FOOTER,
            },
        };
        // SAFETY: The dialog owns the paint DC. Shapes are bounded by initialized rectangles
        // and stock drawing objects are restored when this paint completes.
        unsafe {
            let saved = SaveDC(dc);
            if saved == 0 {
                return false;
            }
            GetClientRect(window, &mut client);
            MapDialogRect(window, &mut pane);
            fill(dc, &client, OUTSIDE);
            let silhouette = frame_points(window, [client.right, client.bottom], self.kind);
            let frame = CreatePolygonRgn(silhouette.as_ptr(), silhouette.len() as i32, WINDING);
            if frame.is_null() {
                polygon(dc, &silhouette, FRAME, FRAME);
            } else {
                FillRgn(dc, frame, self.frame);
            }
            pane.right = client.right - 1;
            FillRect(dc, &pane, self.body);
            let sections: &[i32] = match (self.kind, page) {
                (ABOUT, _) => &[109, 217],
                (NOTICES | PREFERENCES_WARNING, _) => &[],
                (super::SETTINGS, 0) => &[57, 109, 133, 158],
                (super::SETTINGS, 1) => &[57, 82, 106, 144],
                (super::SETTINGS, BASE_ATTACK_PAGE) => &[57, 82],
                (super::SETTINGS, 2) => &[57, 79, 101, 138, 162],
                (super::SETTINGS, 3) => &[57, 79, 138, 159, 198],
                (super::SETTINGS, 4) => &[57, 83],
                (super::SETTINGS, 5) => &[57, 75, 92, 109, 126, 145, 187, 219],
                (super::SETTINGS, 6) => &[57, 84, 110, 136, 174],
                (super::SETTINGS, updates::PAGE) => &[57, 86, 111, 136],
                _ => &[54],
            };
            for &y in sections {
                let mut line = RECT {
                    left: if has_sidebar {
                        134
                    } else {
                        16
                    },
                    top: y,
                    right: if has_sidebar {
                        406
                    } else {
                        344
                    },
                    bottom: y,
                };
                MapDialogRect(window, &mut line);
                fill(
                    dc,
                    &RECT {
                        bottom: line.top + 1,
                        ..line
                    },
                    RULE,
                );
            }
            for line in [
                RECT {
                    left: client.left + 1,
                    right: pane.right,
                    top: pane.top - 1,
                    bottom: pane.top,
                },
                RECT {
                    left: client.left + 1,
                    right: pane.right,
                    top: pane.bottom,
                    bottom: pane.bottom + 1,
                },
                RECT {
                    right: pane.left + 1,
                    ..pane
                },
            ] {
                fill(dc, &line, RULE);
            }
            // Frame the same rasterized region that shapes the window. A separately
            // rounded polygon can fall outside the window clip along the sloped tab.
            if !frame.is_null() {
                SetDCBrushColor(dc, EDGE);
                FrameRgn(dc, frame, GetStockObject(DC_BRUSH) as HBRUSH, 1, 1);
                DeleteObject(frame);
            }
            RestoreDC(dc, saved);
        }
        true
    }

    pub(super) fn draw_navigation(&self, draw: &NMLVCUSTOMDRAW, selected_page: usize) -> u32 {
        if !self.dark.get() {
            return CDRF_DODEFAULT;
        }
        if draw.nmcd.dwDrawStage == CDDS_PREPAINT {
            return CDRF_NOTIFYITEMDRAW | CDRF_NOTIFYPOSTPAINT;
        }
        if draw.nmcd.dwDrawStage == CDDS_POSTPAINT {
            self.draw_group_headings(draw);
            return CDRF_DODEFAULT;
        }
        if draw.nmcd.dwDrawStage != CDDS_ITEMPREPAINT || draw.dwItemType != LVCDI_ITEM {
            return CDRF_DODEFAULT;
        }
        let Some(&(page, _, label)) = SETTINGS_PAGES.get(draw.nmcd.dwItemSpec) else {
            return CDRF_DODEFAULT;
        };
        let selected = page == selected_page;
        let dc = draw.nmcd.hdc;
        let row = RECT {
            left: SIDEBAR_INSET,
            ..draw.nmcd.rc
        };
        let label = desktop::wide(label);
        // SAFETY: This list-view notification lends a valid DC and row bounds for this call.
        // The stock objects and text settings are restored before returning to the control.
        unsafe {
            let saved = SaveDC(dc);
            if saved == 0 {
                return CDRF_DODEFAULT;
            }
            FillRect(dc, &row, self.frame);
            if selected {
                chamfer(dc, row, 5, ACTIVE_ROW, ACTIVE_ROW);
                fill(
                    dc,
                    &RECT {
                        right: row.left + 3,
                        ..row
                    },
                    CYAN,
                );
            }
            draw_text(
                dc,
                &label,
                RECT {
                    left: row.left + 12,
                    right: row.right - 4,
                    ..row
                },
                INK,
                DT_NOPREFIX,
            );
            if selected && keyboard_focus(draw.nmcd.hdr.hwndFrom) {
                outline(dc, row, CYAN);
            }
            RestoreDC(dc, saved);
        }
        CDRF_SKIPDEFAULT
    }
    fn draw_group_headings(&self, draw: &NMLVCUSTOMDRAW) {
        let dc = draw.nmcd.hdc;
        let window = draw.nmcd.hdr.hwndFrom;
        // SAFETY: The print or paint notification lends a valid DC and list HWND. Each
        // initialized group rectangle and text buffer is borrowed only for a synchronous call.
        unsafe {
            let saved = SaveDC(dc);
            if saved == 0 {
                return;
            }
            for (group, label) in SETTINGS_GROUPS.into_iter().enumerate() {
                let mut header = RECT {
                    top: LVGGR_HEADER as i32,
                    ..Default::default()
                };
                if SendMessageW(window, LVM_GETGROUPRECT, group, (&raw mut header) as isize) == 0 {
                    continue;
                }
                let label = desktop::wide(label);
                let len = (label.len() - 1) as i32;
                let mut size = SIZE::default();
                GetTextExtentPoint32W(dc, label.as_ptr(), len, &mut size);
                FillRect(dc, &header, self.frame);
                let bounds = RECT {
                    left: SIDEBAR_INSET,
                    ..header
                };
                draw_text(dc, &label, bounds, MUTED, DT_NOPREFIX);
                let left = bounds.left + size.cx + 7;
                let top = (header.top + header.bottom) / 2;
                if left < header.right - 4 {
                    fill(
                        dc,
                        &RECT {
                            left,
                            top,
                            right: header.right - 4,
                            bottom: top + 1,
                        },
                        RULE,
                    );
                }
            }
            RestoreDC(dc, saved);
        }
    }
}

impl Drop for Style {
    fn drop(&mut self) {
        for brush in
            [self.body, self.frame, self.field].into_iter().filter(|brush| !brush.is_null())
        {
            // SAFETY: The Style owns these brushes and the dialog has destroyed its children.
            unsafe { DeleteObject(brush) };
        }
    }
}

fn frame_points(window: HWND, [width, height]: [i32; 2], kind: u16) -> [POINT; 7] {
    let mut title = RECT {
        bottom: TITLE_STEP,
        ..Default::default()
    };
    // SAFETY: MapDialogRect converts the initialized units using the live Settings font.
    unsafe { MapDialogRect(window, &mut title) };
    panel::frame_points(
        [width, height],
        width
            * if kind != super::SETTINGS {
                62
            } else {
                44
            }
            / 100,
        title.bottom,
    )
}

/// # Safety
/// Windows supplies the owned list view and its synchronous message arguments.
unsafe extern "system" fn navigation_proc(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _data: usize,
) -> LRESULT {
    // SAFETY: The sidebar lives on the dialog's UI thread. The hit-test rectangles are
    // borrowed only for their synchronous messages and the subclass uses no retained data.
    unsafe {
        if message == WM_NCDESTROY {
            RemoveWindowSubclass(window, Some(navigation_proc), id);
        }
        if matches!(message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK)
        {
            let point = POINT {
                x: i32::from(l as i16),
                y: i32::from((l >> 16) as i16),
            };
            for group in 0..SETTINGS_GROUPS.len() {
                let mut header = RECT {
                    top: LVGGR_HEADER as i32,
                    ..Default::default()
                };
                if SendMessageW(window, LVM_GETGROUPRECT, group, (&raw mut header) as isize) != 0
                    && PtInRect(&header, point) != 0
                {
                    return 0;
                }
            }
        }
        DefSubclassProc(window, message, w, l)
    }
}

/// # Safety
/// Windows supplies the owning control and a retained pointer to its Settings style.
unsafe extern "system" fn control_proc(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    if message == WM_NCDESTROY {
        // SAFETY: Only this callback unregisters its own subclass on the window thread.
        unsafe { RemoveWindowSubclass(window, Some(control_proc), id) };
    }
    // SAFETY: The dialog's stable style outlives its child controls and all their messages.
    let style = unsafe { &*(data as *const Style) };
    let id = id as i32;
    let number = NUMBER_FIELDS.contains(&id);
    let edit = number || id == ABOUT_PATH;
    if style.dark.get() && edit && message == WM_NCCALCSIZE && l != 0 {
        // SAFETY: The underlying edit establishes its standard client rectangle first.
        // Both message variants lend a writable client rectangle for this callback.
        let result = unsafe { DefSubclassProc(window, message, w, l) };
        let rect = if w == 0 {
            // SAFETY: With a zero wParam, lParam points directly at the writable RECT.
            unsafe { &mut *(l as *mut RECT) }
        } else {
            // SAFETY: With nonzero wParam, the first RECT holds the new client bounds.
            unsafe { &mut (*(l as *mut NCCALCSIZE_PARAMS)).rgrc[0] }
        };
        rect.left += 1;
        rect.right -= 1;
        rect.top += 1;
        rect.bottom -= 1;
        if !number || centre_edit_client(window, rect) {
            return 0;
        }
        return result;
    }
    if style.dark.get()
        && (edit || matches!(id, 151 | 189))
        && (matches!(message, WM_NCPAINT | WM_SETFOCUS | WM_KILLFOCUS)
            || (message == WM_PRINT && edit))
    {
        // SAFETY: The native field draws its input, selection and caret. The dark numeric
        // frame handles its own non-client painting to avoid drawing a second native border.
        let result = if edit && message == WM_NCPAINT {
            0
        } else {
            // SAFETY: All arguments are forwarded unchanged to the native subclass chain.
            unsafe { DefSubclassProc(window, message, w, l) }
        };
        // SAFETY: The field and optional print DC are live for this synchronous repaint.
        unsafe {
            paint_field_frame(
                window,
                edit,
                if message == WM_PRINT {
                    w as HDC
                } else {
                    null_mut()
                },
            )
        };
        return result;
    }
    if style.dark.get() && !edit {
        match message {
            WM_ERASEBKGND => return 1,
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                // SAFETY: This handles WM_PAINT for the owned control. The borrowed DC is
                // valid only between BeginPaint and EndPaint, which are paired here.
                unsafe {
                    let dc = BeginPaint(window, &mut paint);
                    if !dc.is_null() {
                        paint_control(window, dc, id);
                        EndPaint(window, &paint);
                    }
                }
                return 0;
            }
            WM_PRINT | WM_PRINTCLIENT if w != 0 => {
                // SAFETY: The print message supplies a DC whose origin is the child window.
                unsafe { paint_control(window, w as HDC, id) };
                return 0;
            }
            _ => {}
        }
    }
    // SAFETY: Forward the untouched native message on the subclass chain. Windows handles
    // all keyboard, mouse, dialog, accessibility, value and notification behaviour.
    let result = unsafe { DefSubclassProc(window, message, w, l) };
    if style.dark.get()
        && matches!(
            message,
            BM_SETCHECK
                | BM_SETSTATE
                | BM_SETSTYLE
                | BM_CLICK
                | CB_SETCURSEL
                | CB_SHOWDROPDOWN
                | HKM_SETHOTKEY
                | WM_ENABLE
                | WM_SETTEXT
                | WM_SETFOCUS
                | WM_KILLFOCUS
                | WM_UPDATEUISTATE
                | WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_KEYDOWN
                | WM_KEYUP
                | WM_SYSKEYDOWN
                | WM_SYSKEYUP
        )
    {
        // SAFETY: Windows validates this HWND after native message handling. No pointers are retained.
        unsafe { InvalidateRect(window, null_mut(), 0) };
    }
    result
}

// The native edit uses this inset as its actual client area, including caret and selection.
fn centre_edit_client(window: HWND, rect: &mut RECT) -> bool {
    let mut metrics = TEXTMETRICW::default();
    // SAFETY: The owned edit lends a DC while measuring its current font. The previous
    // object is restored and the borrowed DC is released before returning.
    let measured = unsafe {
        let dc = GetDC(window);
        if dc.is_null() {
            return false;
        }
        let font = SendMessageW(window, WM_GETFONT, 0, 0) as HFONT;
        let old = if font.is_null() {
            null_mut()
        } else {
            SelectObject(dc, font as HGDIOBJ)
        };
        let measured = GetTextMetricsW(dc, &mut metrics) != 0;
        if !old.is_null() {
            SelectObject(dc, old);
        }
        ReleaseDC(window, dc);
        measured
    };
    if !measured {
        return false;
    }
    // Retain a spare pixel beyond the font height on either side of the native line.
    let padding = rect.bottom - rect.top - metrics.tmHeight - 2;
    if padding <= 0 {
        return false;
    }
    rect.top += padding / 2;
    rect.bottom -= padding - padding / 2;
    true
}

/// # Safety
/// The caller supplies a live field window and, for printing, its borrowed window DC.
unsafe fn paint_field_frame(window: HWND, padded: bool, print_dc: HDC) {
    let mut rect = RECT::default();
    // SAFETY: The field owns this non-client frame. The window DC is acquired and released
    // here when no print DC was supplied, and all drawing state is restored.
    unsafe {
        if GetWindowRect(window, &mut rect) == 0 {
            return;
        }
        let bounds = RECT {
            left: 0,
            top: 0,
            right: rect.right - rect.left,
            bottom: rect.bottom - rect.top,
        };
        let dc = if print_dc.is_null() {
            GetWindowDC(window)
        } else {
            print_dc
        };
        if !dc.is_null() {
            let saved = SaveDC(dc);
            if saved != 0 {
                if padded {
                    let mut origin = POINT::default();
                    let mut client = RECT::default();
                    if ClientToScreen(window, &mut origin) != 0
                        && GetClientRect(window, &mut client) != 0
                    {
                        let left = origin.x - rect.left;
                        let top = origin.y - rect.top;
                        ExcludeClipRect(dc, left, top, left + client.right, top + client.bottom);
                        fill(dc, &bounds, FIELD);
                    }
                }
                outline(
                    dc,
                    bounds,
                    if GetFocus() == window {
                        CYAN
                    } else {
                        EDGE
                    },
                );
                RestoreDC(dc, saved);
            }
            if print_dc.is_null() {
                ReleaseDC(window, dc);
            }
        }
    }
}

/// # Safety
/// The combo is a live string combo owned by Settings and the index is a native item index.
unsafe fn combo_label(window: HWND, item: usize, label: &mut [u16]) {
    // SAFETY: The length and text requests are synchronous on the owning UI thread. The
    // native control writes only the measured length and terminating NUL into the buffer.
    unsafe {
        let length = SendMessageW(window, CB_GETLBTEXTLEN, item, 0);
        if (0..label.len() as isize).contains(&length) {
            SendMessageW(window, CB_GETLBTEXT, item, label.as_mut_ptr() as isize);
        }
    }
}

/// # Safety
/// The control and its paint or print DC must remain live throughout the call.
unsafe fn paint_control(window: HWND, dc: HDC, id: i32) {
    let mut rect = RECT::default();
    let mut label = [0u16; 256];
    // SAFETY: The HWND and DC are borrowed for this paint. All text and geometry buffers
    // are initialized, bounded and passed only to synchronous APIs. DC state is restored.
    unsafe {
        let saved = SaveDC(dc);
        if saved == 0 {
            return;
        }
        GetClientRect(window, &mut rect);
        let dpi = GetDpiForWindow(window).max(96) as i32;
        let px = |logical| (logical * dpi + 48) / 96;
        let font = SendMessageW(window, WM_GETFONT, 0, 0) as HFONT;
        if !font.is_null() {
            SelectObject(dc, font as HGDIOBJ);
        }
        let enabled = IsWindowEnabled(window) != 0;
        let ink = if enabled {
            INK
        } else {
            DISABLED
        };
        let focus = keyboard_focus(window);
        let accelerator =
            if SendMessageW(window, WM_QUERYUISTATE, 0, 0) & UISF_HIDEACCEL as isize != 0 {
                DT_HIDEPREFIX
            } else {
                0
            };
        if COMBOS.contains(&id) {
            let selection = SendMessageW(window, CB_GETCURSEL, 0, 0);
            if selection >= 0 {
                combo_label(window, selection as usize, &mut label);
            }
            fill(dc, &rect, BODY);
            let open = SendMessageW(window, CB_GETDROPPEDSTATE, 0, 0) != 0;
            let edge = if focus || open {
                CYAN
            } else {
                EDGE
            };
            chamfer(dc, rect, px(5), edge, FIELD);
            let x = rect.right - px(14);
            fill(
                dc,
                &RECT {
                    left: x - px(13),
                    right: x - px(13) + 1,
                    top: rect.top + px(3),
                    bottom: rect.bottom - px(3),
                },
                RULE,
            );
            let y = (rect.top + rect.bottom) / 2;
            SelectObject(dc, GetStockObject(DC_PEN));
            SetDCPenColor(dc, ink);
            let chevron = [
                POINT {
                    x: x - px(4),
                    y: y - px(2),
                },
                POINT {
                    x,
                    y: y + px(2),
                },
                POINT {
                    x: x + px(4),
                    y: y - px(2),
                },
            ];
            Polyline(dc, chevron.as_ptr(), chevron.len() as i32);
            draw_text(
                dc,
                &label,
                RECT {
                    left: rect.left + px(7),
                    right: x - px(7),
                    ..rect
                },
                ink,
                DT_NOPREFIX,
            );
        } else if matches!(id, 151 | 189) {
            let (key, modifiers) = super::read_shortcut(GetParent(window), id);
            let caption = if key == 0 {
                String::new()
            } else {
                preferences::RecipeSettings {
                    key,
                    modifiers,
                    ..Default::default()
                }
                .shortcut_label()
            };
            let label = desktop::wide(&caption);
            fill(dc, &rect, BODY);
            chamfer(
                dc,
                rect,
                px(5),
                if focus {
                    CYAN
                } else {
                    EDGE
                },
                FIELD,
            );
            draw_text(
                dc,
                &label,
                RECT {
                    left: rect.left + px(7),
                    ..rect
                },
                ink,
                DT_NOPREFIX,
            );
        } else {
            let count = GetWindowTextW(window, label.as_mut_ptr(), label.len() as i32);
            let label = &label[..count.max(0) as usize];
            let state = SendMessageW(window, BM_GETSTATE, 0, 0) as u32;
            if id == SETTINGS_CLOSE {
                let surface = if state & (BST_HOT | BST_PUSHED) != 0 {
                    ACTIVE_ROW
                } else {
                    FRAME
                };
                fill(dc, &rect, surface);
                let x = (rect.left + rect.right) / 2;
                let y = (rect.top + rect.bottom) / 2;
                let arm = px(4);
                SelectObject(dc, GetStockObject(DC_PEN));
                SetDCPenColor(
                    dc,
                    if focus {
                        CYAN
                    } else {
                        INK
                    },
                );
                for ends in [
                    [
                        POINT {
                            x: x - arm,
                            y: y - arm,
                        },
                        POINT {
                            x: x + arm,
                            y: y + arm,
                        },
                    ],
                    [
                        POINT {
                            x: x - arm,
                            y: y + arm,
                        },
                        POINT {
                            x: x + arm,
                            y: y - arm,
                        },
                    ],
                ] {
                    Polyline(dc, ends.as_ptr(), ends.len() as i32);
                }
                if focus {
                    outline(dc, rect, CYAN);
                }
            } else if TOGGLES.contains(&id) {
                fill(dc, &rect, BODY);
                let check = SendMessageW(window, BM_GETCHECK, 0, 0) as u32;
                let active = check != BST_UNCHECKED;
                let compact = WAVE_STAGE_FIELDS.contains(&id)
                    || matches!(id, 209 | 210 | ZIPLINE_PILLAR | 212)
                    || id == WAVE_SELECT_ALL;
                let height = px(if compact {
                    13
                } else {
                    16
                })
                .min(rect.bottom - 1);
                let width = if compact {
                    height
                } else {
                    px(53)
                };
                let left = if compact {
                    rect.left + 1
                } else {
                    rect.right - width
                };
                let top = (rect.bottom - height) / 2;
                let stamp = RECT {
                    left,
                    top,
                    right: left + width,
                    bottom: top + height,
                };
                let emphasized = focus || (enabled && state & (BST_HOT | BST_PUSHED) != 0);
                let border = if emphasized || (enabled && active) {
                    CYAN
                } else {
                    EDGE
                };
                let background = if enabled && active {
                    CYAN
                } else if active {
                    ACTIVE_ROW
                } else {
                    FIELD
                };
                chamfer(
                    dc,
                    stamp,
                    px(if compact {
                        3
                    } else {
                        5
                    }),
                    border,
                    background,
                );
                if compact && active {
                    let y = stamp.top + height / 2;
                    let x = stamp.left + height / 4;
                    let check_line = [
                        POINT {
                            x,
                            y,
                        },
                        POINT {
                            x: stamp.left + height / 2,
                            y: y + height / 5,
                        },
                        POINT {
                            x: stamp.right - height / 5,
                            y: y - height / 4,
                        },
                    ];
                    let mixed = [
                        POINT {
                            x,
                            y,
                        },
                        POINT {
                            x: stamp.right - height / 5,
                            y,
                        },
                    ];
                    let points = if check == BST_INDETERMINATE {
                        &mixed[..]
                    } else {
                        &check_line[..]
                    };
                    SelectObject(dc, GetStockObject(DC_PEN));
                    SetDCPenColor(
                        dc,
                        if enabled {
                            BODY
                        } else {
                            DISABLED
                        },
                    );
                    Polyline(dc, points.as_ptr(), points.len() as i32);
                } else if !compact {
                    let value = desktop::wide(if active {
                        "ON"
                    } else {
                        "OFF"
                    });
                    draw_text(
                        dc,
                        &value,
                        stamp,
                        if enabled && active {
                            BODY
                        } else {
                            ink
                        },
                        DT_CENTER | DT_NOPREFIX,
                    );
                }
                let label_bounds = if compact {
                    RECT {
                        left: stamp.right + px(7),
                        ..rect
                    }
                } else {
                    RECT {
                        right: stamp.left - px(12),
                        ..rect
                    }
                };
                draw_text(dc, label, label_bounds, ink, accelerator);
                if focus {
                    outline(dc, rect, CYAN);
                }
            } else {
                let primary = matches!(id, IDOK | updates::CHECK) && enabled;
                let surface = if primary {
                    if state & BST_PUSHED != 0 {
                        PRESSED_AMBER
                    } else {
                        AMBER
                    }
                } else if state & (BST_PUSHED | BST_HOT) != 0 && enabled {
                    ACTIVE_ROW
                } else {
                    FRAME
                };
                fill(
                    dc,
                    &rect,
                    if (125..=127).contains(&id) || matches!(id, updates::CHECK | updates::RELEASE)
                    {
                        BODY
                    } else {
                        FRAME
                    },
                );
                let outline = if focus {
                    CYAN
                } else if primary {
                    surface
                } else {
                    EDGE
                };
                let points = crate::window::hud_panel_points(rect.right, rect.bottom, 0);
                polygon(dc, &points, outline, surface);
                draw_text(
                    dc,
                    label,
                    rect,
                    if primary {
                        BODY
                    } else {
                        ink
                    },
                    accelerator | DT_CENTER,
                );
            }
        }
        RestoreDC(dc, saved);
    }
}

/// # Safety
/// The caller supplies the live control on the Settings UI thread.
unsafe fn keyboard_focus(window: HWND) -> bool {
    // SAFETY: The calls read focus and UI state by handle using scalar messages.
    unsafe {
        GetFocus() == window
            && SendMessageW(window, WM_QUERYUISTATE, 0, 0) & UISF_HIDEFOCUS as isize == 0
    }
}

/// # Safety
/// The caller supplies a live drawing DC and restores its previous state.
unsafe fn outline(dc: HDC, rect: RECT, colour: COLORREF) {
    // SAFETY: The stock brush and the rectangle stay valid for this synchronous call.
    unsafe {
        SetDCBrushColor(dc, colour);
        FrameRect(dc, &rect, GetStockObject(DC_BRUSH) as HBRUSH);
    }
}

/// # Safety
/// The caller supplies a live drawing DC and restores its previous state.
unsafe fn chamfer(dc: HDC, rect: RECT, cut: i32, border: COLORREF, background: COLORREF) {
    let cut = cut.min((rect.bottom - rect.top) / 2);
    let right = rect.right - 1;
    let bottom = rect.bottom - 1;
    let points = [
        POINT {
            x: rect.left,
            y: rect.top,
        },
        POINT {
            x: right,
            y: rect.top,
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
            x: rect.left,
            y: bottom,
        },
    ];
    // SAFETY: The polygon uses initialized points and the same live DC borrowed by the caller.
    unsafe { polygon(dc, &points, border, background) };
}

/// # Safety
/// The caller supplies a live drawing DC and restores its previous state.
unsafe fn draw_text(dc: HDC, label: &[u16], mut bounds: RECT, ink: COLORREF, flags: u32) {
    let count = label.iter().position(|&ch| ch == 0).unwrap_or(label.len());
    // SAFETY: DrawTextW reads at most count UTF-16 units, for the duration of this call.
    unsafe {
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, ink);
        DrawTextW(
            dc,
            label.as_ptr(),
            count as i32,
            &mut bounds,
            flags | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
    }
}
