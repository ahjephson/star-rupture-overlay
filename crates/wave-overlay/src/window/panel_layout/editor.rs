//! A separate, temporary editing window. The regular HUD remains click-through.
use super::{Bounds, Geometry, KEY_WAS_DOWN, Offset, Panel, Positions, Side, clamp, is_undo_key};
use crate::window::{render::RenderSurface, rgb, wide};
use anyhow::{Result, ensure};
use std::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::WM_MOUSELEAVE,
        Input::KeyboardAndMouse::{
            GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
            VK_ESCAPE, VK_RETURN,
        },
        WindowsAndMessaging::*,
    },
};

pub(in crate::window) const FINISHED: u32 = WM_APP + 43;
const MK_SHIFT: usize = 0x0004; // Win32 mouse-message flag.
const AXIS_THRESHOLD: i32 = 4;
const RESET_BUTTON: usize = 1;
const UNDO_BUTTON: usize = 5;
const TOOLBAR_WIDTH: i32 = 526;
const SCENE_ALPHA: u8 = 145;
const BUTTON_LABELS: [&str; 6] = ["Save", "Reset", "Cancel", "Left", "Right", "Undo"];
const TOOLBAR_BG: [u8; 3] = [7, 12, 16];
type LayoutEdit = (Positions, Option<Side>, bool);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Finish {
    Save,
    Cancel,
}

#[derive(Clone, Copy)]
enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy)]
struct Drag {
    panel: Panel,
    pointer: Offset,
    start: Offset,
    previous: Option<Offset>,
    axis: Option<Axis>,
}

struct State {
    owner: HWND,
    game: HWND,
    game_pid: u32,
    geometry: Geometry,
    defaults: [[Bounds; 3]; 3],
    ui_scale: f32,
    surface: RefCell<RenderSurface>,
    font: HFONT,
    cancel_hint_width: i32,
    positions: Cell<Positions>,
    side: Cell<Option<Side>>,
    custom: Cell<bool>,
    history: RefCell<Vec<LayoutEdit>>,
    drag: Cell<Option<Drag>>,
    front: Cell<Option<Panel>>,
    pressed_button: Cell<Option<usize>>,
    hovered_button: Cell<Option<usize>>,
    tracking_mouse: Cell<bool>,
    #[cfg(test)]
    last_present_succeeded: Cell<bool>,
    activated: Cell<bool>,
    finish: Cell<Option<Finish>>,
}

impl State {
    fn default_bounds(&self, panel: Panel) -> Bounds {
        let preset = match self.side.get() {
            None => 0,
            Some(Side::Left) => 1,
            Some(Side::Right) => 2,
        };
        self.defaults[preset][panel as usize]
    }

    fn bounds(&self, panel: Panel) -> Bounds {
        let base = self.default_bounds(panel);
        let origin = self.positions.get()[panel as usize].map_or(base.origin, |position| {
            clamp(position, base.size, self.geometry.viewport.client)
        });
        Bounds {
            origin,
            ..base
        }
    }

    fn set(&self, panel: Panel, value: Option<Offset>) {
        let mut positions = self.positions.get();
        positions[panel as usize] = value;
        self.positions.set(positions);
    }

    fn begin(&self, point: Offset) -> bool {
        let target =
            self.front.get().filter(|&panel| self.bounds(panel).contains(point)).or_else(|| {
                Panel::ALL.into_iter().rev().find(|&panel| self.bounds(panel).contains(point))
            });
        let Some(panel) = target else {
            return false;
        };
        self.drag.set(Some(Drag {
            panel,
            pointer: point,
            start: self.bounds(panel).origin,
            previous: self.positions.get()[panel as usize],
            axis: None,
        }));
        self.front.set(Some(panel));
        true
    }

    fn move_to(&self, point: Offset, constrain: bool) {
        if let Some(mut drag) = self.drag.get() {
            let mut delta = [point[0] - drag.pointer[0], point[1] - drag.pointer[1]];
            let [x, y] = delta.map(i32::abs);
            if drag.axis.is_none() && x.max(y) >= AXIS_THRESHOLD {
                drag.axis = Some(if x >= y {
                    Axis::Horizontal
                } else {
                    Axis::Vertical
                });
                self.drag.set(Some(drag));
            }
            if constrain {
                match drag.axis {
                    Some(Axis::Horizontal) => delta[1] = 0,
                    Some(Axis::Vertical) => delta[0] = 0,
                    None => delta = [0, 0],
                }
            }
            let candidate = std::array::from_fn(|i| drag.start[i] + delta[i]);
            let position = clamp(
                candidate,
                self.default_bounds(drag.panel).size,
                self.geometry.viewport.client,
            );
            self.set(
                drag.panel,
                if position == drag.start {
                    drag.previous
                } else {
                    Some(position)
                },
            );
        }
    }

    fn snapshot(&self) -> LayoutEdit {
        (self.positions.get(), self.side.get(), self.custom.get())
    }

    fn record_change(&self, previous: LayoutEdit) {
        if previous != self.snapshot() {
            self.history.borrow_mut().push(previous);
        }
    }

    fn complete_drag(&self) {
        if let Some(drag) = self.drag.take() {
            let (mut positions, side, custom) = self.snapshot();
            positions[drag.panel as usize] = drag.previous;
            self.record_change((positions, side, custom));
        }
    }

    fn undo(&self) {
        if let Some((positions, side, custom)) = self.history.borrow_mut().pop() {
            self.positions.set(positions);
            self.side.set(side);
            self.custom.set(custom);
        }
    }

    fn button_enabled(&self, index: usize) -> bool {
        index != UNDO_BUTTON || !self.history.borrow().is_empty()
    }

    fn cancel_drag(&self) {
        if let Some(drag) = self.drag.take() {
            self.set(drag.panel, drag.previous);
        }
    }

    fn finish(&self, window: HWND, result: Finish) {
        if self.finish.get().is_none() {
            self.cancel_drag();
            self.finish.set(Some(result));
            release_capture(window);
            // SAFETY: Queue only the scalar identity of this live editor to its main window.
            unsafe { PostMessageW(self.owner, FINISHED, window as usize, 0) };
        }
    }

    fn px(&self, value: i32) -> i32 {
        (value as f32 * self.ui_scale).round() as i32
    }

    fn controls(&self) -> Bounds {
        let width = self.px(TOOLBAR_WIDTH);
        Bounds {
            origin: [(self.geometry.viewport.client[0] - width) / 2, self.px(12)],
            size: [width, self.px(132)],
        }
    }

    fn toolbar_bounds(&self, x: i32, y: i32, width: i32, height: i32) -> Bounds {
        let [left, top] = self.controls().origin;
        Bounds {
            origin: [left + self.px(x), top + self.px(y)],
            size: [self.px(x + width) - self.px(x), self.px(y + height) - self.px(y)],
        }
    }

    fn button(&self, index: usize) -> Bounds {
        let (x, y, width) = match index {
            0 => (414, 86, 98),
            RESET_BUTTON => (88, 86, 82),
            2 => (326, 86, 80),
            3 => (382, 39, 60),
            4 => (442, 39, 70),
            UNDO_BUTTON => (14, 86, 66),
            _ => unreachable!("Unknown toolbar button"),
        };
        self.toolbar_bounds(x, y, width, 32)
    }

    fn shortcut_hints(&self) -> [(Bounds, Bounds); 2] {
        let mut cancel_text = self.toolbar_bounds(0, 140, TOOLBAR_WIDTH, 25);
        cancel_text.origin[0] += cancel_text.size[0] - self.cancel_hint_width;
        cancel_text.size[0] = self.cancel_hint_width;
        let cancel_key = Bounds {
            origin: [cancel_text.origin[0] - self.px(51), cancel_text.origin[1]],
            size: [self.px(43), cancel_text.size[1]],
        };
        [
            (self.toolbar_bounds(0, 140, 72, 25), self.toolbar_bounds(80, 140, 65, 25)),
            (cancel_key, cancel_text),
        ]
    }

    fn button_at(&self, point: Offset) -> Option<usize> {
        (0..BUTTON_LABELS.len())
            .find(|&index| self.button_enabled(index) && self.button(index).contains(point))
    }

    fn update_hover(&self, window: HWND, point: Offset) -> bool {
        if !self.tracking_mouse.get() {
            let mut event = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: window,
                dwHoverTime: 0,
            };
            // SAFETY: Track only the live editor, with a local initialized event structure.
            self.tracking_mouse.set(unsafe { TrackMouseEvent(&mut event) } != 0);
        }
        let hit = self.button_at(point);
        self.hovered_button.replace(hit) != hit
    }

    fn choose_side(&self, side: Option<Side>) {
        let previous = self.snapshot();
        self.side.set(side);
        self.custom.set(false);
        self.positions.set([None; 3]);
        self.record_change(previous);
    }
}

impl Drop for State {
    fn drop(&mut self) {
        if !self.font.is_null() {
            // SAFETY: This font is owned by this State. Painting restores the previous font.
            unsafe { DeleteObject(self.font) };
        }
    }
}

pub(super) struct Editor {
    window: HWND,
    state: Box<State>,
}

impl Editor {
    pub(super) fn new(
        owner: HWND,
        game: HWND,
        geometry: Geometry,
        defaults: [[Bounds; 3]; 3],
        positions: Positions,
        side: Option<Side>,
        custom: bool,
    ) -> Result<Self> {
        let mut game_pid = 0;
        // SAFETY: The borrowed game HWND is queried into an initialized stack scalar.
        unsafe { GetWindowThreadProcessId(game, &mut game_pid) };
        ensure!(game_pid != 0, "The game window is unavailable");
        let [width, height] = geometry.viewport.client;
        let surface = RenderSurface::new(null_mut(), width, height).ok_or_else(|| {
            anyhow::anyhow!("Could not allocate the panel-position editor's drawing surface")
        })?;
        let ui_scale = (height as f32 / 1080.0)
            .max(geometry.viewport.dpi as f32 / 96.0)
            .clamp(1.0, 1.5)
            .min((width.saturating_sub(16) as f32) / TOOLBAR_WIDTH as f32);
        let face = wide("Oxanium");
        // SAFETY: The font name is terminated and remains live during the call.
        let font = unsafe {
            CreateFontW(
                -(15.0 * ui_scale).round() as i32,
                0,
                0,
                0,
                FW_SEMIBOLD as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                ANTIALIASED_QUALITY as u32,
                DEFAULT_PITCH as u32,
                face.as_ptr(),
            )
        };
        // SAFETY: Measure the label with the same selected font as the editor, then restore the DC.
        let cancel_hint_width = unsafe {
            let dc = surface.dc();
            let selected = if font.is_null() {
                GetStockObject(DEFAULT_GUI_FONT)
            } else {
                font
            };
            let previous = SelectObject(dc, selected);
            let text = wide("Cancel");
            let mut size = SIZE::default();
            let measured =
                GetTextExtentPoint32W(dc, text.as_ptr(), (text.len() - 1) as i32, &mut size);
            SelectObject(dc, previous);
            if measured != 0 {
                size.cx
            } else {
                (66.0 * ui_scale).round() as i32
            }
        };
        let state = Box::new(State {
            owner,
            game,
            game_pid,
            geometry,
            defaults,
            ui_scale,
            surface: RefCell::new(surface),
            font,
            cancel_hint_width,
            positions: Cell::new(positions),
            side: Cell::new(side),
            custom: Cell::new(custom),
            history: RefCell::new(Vec::new()),
            drag: Cell::new(None),
            front: Cell::new(None),
            pressed_button: Cell::new(None),
            hovered_button: Cell::new(None),
            tracking_mouse: Cell::new(false),
            #[cfg(test)]
            last_present_succeeded: Cell::new(false),
            activated: Cell::new(false),
            finish: Cell::new(None),
        });
        let class = wide("StarRuptureOverlayPanelLayout");
        let caption = wide("StarRupture Overlay panel positions");
        let [x, y] = geometry.origin;
        // SAFETY: The UI thread owns the editor. The class and title strings remain live
        // during registration/creation. Its boxed callback state outlives the HWND.
        let window = unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: module,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: class.as_ptr(),
                ..Default::default()
            });
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                class.as_ptr(),
                caption.as_ptr(),
                WS_POPUP,
                x,
                y,
                width,
                height,
                null_mut(),
                null_mut(),
                module,
                (&*state as *const State).cast(),
            )
        };
        ensure!(!window.is_null(), "Could not create the panel-position editor");
        Ok(Self {
            window,
            state,
        })
    }

    pub(super) fn show(&self) -> Result<()> {
        ensure!(
            present(self.window, &self.state, None),
            "Could not draw the panel-position editor"
        );
        // SAFETY: All writes target only this editor HWND. Its Win32 callback observes stable
        // interior-mutable state and no exclusive borrow is live across dispatch.
        unsafe {
            ensure!(
                SetWindowPos(
                    self.window,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW
                ) != 0,
                "Could not show the panel-position editor"
            );
            SetForegroundWindow(self.window);
        }
        ensure!(
            self.is_foreground(),
            "Could not focus the panel-position editor. Try again from the tray."
        );
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn button_bounds(&self, index: usize) -> Bounds {
        self.state.button(index)
    }

    #[cfg(test)]
    pub(super) fn panel_bounds(&self, panel: Panel) -> Bounds {
        self.state.bounds(panel)
    }

    #[cfg(test)]
    pub(super) fn check_toolbar(&self, capture: Option<&std::path::Path>) -> Result<()> {
        ensure!(present(self.window, &self.state, None), "Could not present the editor fixture");
        let toolbar = self.state.controls().rect();
        let [(undo_key, undo_text), (cancel_key, cancel_text)] = self.state.shortcut_hints();
        assert_eq!(undo_key.rect().left, toolbar.left);
        assert_eq!(cancel_text.rect().right, toolbar.right);
        let undo_gap = undo_text.rect().left - undo_key.rect().right;
        let cancel_gap = cancel_text.rect().left - cancel_key.rect().right;
        assert!((undo_gap - cancel_gap).abs() <= 1);
        let check = |mut surface: std::cell::RefMut<'_, RenderSurface>| {
            surface.update_pixels(|pixels, width| {
                let toolbar_alpha = pixels[toolbar.top as usize * width + toolbar.left as usize][3];
                assert_eq!(toolbar_alpha, 255);
                assert_eq!(pixels[0][3], SCENE_ALPHA);
            });
        };
        check(self.state.surface.borrow_mut());
        ensure!(
            present(self.window, &self.state, Some(toolbar)),
            "Could not update the editor fixture's dirty toolbar"
        );
        check(self.state.surface.borrow_mut());
        let surface = self.state.surface.borrow();
        // SAFETY: Select the fixture's live font into its owned DC and restore its previous font.
        unsafe {
            let previous = SelectObject(surface.dc(), self.state.font);
            let mut clipped = Vec::new();
            for (index, label) in BUTTON_LABELS.iter().enumerate() {
                let text = wide(label);
                let mut size = SIZE::default();
                let measured = GetTextExtentPoint32W(
                    surface.dc(),
                    text.as_ptr(),
                    (text.len() - 1) as i32,
                    &mut size,
                ) != 0;
                let width = self.state.button(index).size[0];
                if !measured || size.cx + self.state.px(8) > width {
                    clipped.push(format!("{label}: {} px in {width} px", size.cx));
                }
            }
            SelectObject(surface.dc(), previous);
            ensure!(
                clipped.is_empty(),
                "Toolbar label padding at {:?}: {}",
                surface.size(),
                clipped.join(", ")
            );
        }
        if let Some(path) = capture {
            let mut toolbar = toolbar;
            toolbar.bottom = undo_key.rect().bottom + self.state.px(2);
            crate::dialogs::capture_paint(
                toolbar.right - toolbar.left,
                toolbar.bottom - toolbar.top,
                path,
                |dc| {
                    // SAFETY: Change only the local capture DC's origin during its synchronous draw.
                    unsafe { SetViewportOrgEx(dc, -toolbar.left, -toolbar.top, null_mut()) };
                    draw(&self.state, dc, toolbar);
                },
            )?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn prime_for_input(&self) {
        assert!(present(self.window, &self.state, None));
    }

    #[cfg(test)]
    pub(super) fn presented_pixel(&self, [x, y]: Offset) -> u32 {
        assert!(self.state.last_present_succeeded.get());
        // SAFETY: Read the retained input-driven frame from the fixture's live DIB.
        unsafe { GetPixel(self.state.surface.borrow().dc(), x, y) }
    }

    #[cfg(test)]
    pub(super) fn draw_test_pixel(&self, dirty: RECT, [x, y]: Offset) -> u32 {
        let surface = self.state.surface.borrow();
        draw(&self.state, surface.dc(), dirty);
        // SAFETY: Read a pixel from the test editor's owned off-screen bitmap.
        unsafe { GetPixel(surface.dc(), x, y) }
    }

    pub(super) fn handle(&self) -> HWND {
        self.window
    }
    pub(super) fn game(&self) -> HWND {
        self.state.game
    }
    pub(super) fn game_is_live(&self) -> bool {
        let mut pid = 0;
        // SAFETY: The borrowed game HWND is queried into an initialized stack scalar.
        unsafe { GetWindowThreadProcessId(self.state.game, &mut pid) };
        pid == self.state.game_pid
    }

    pub(super) fn restore_game_focus(&self) {
        // SAFETY: The same game HWND and PID were checked by the caller. Activate it only
        // while the editor is foreground, before destroying the foreground window.
        unsafe {
            if self.is_foreground() && IsWindowVisible(self.state.game) != 0 {
                SetForegroundWindow(self.state.game);
            }
        }
    }

    pub(super) fn geometry(&self) -> Geometry {
        self.state.geometry
    }
    pub(super) fn finished(&self) -> bool {
        self.state.finish.get().is_some()
    }
    pub(super) fn accepted(&self) -> Option<(Positions, Option<Side>, bool)> {
        (self.state.finish.get() == Some(Finish::Save)).then(|| self.state.snapshot())
    }
    pub(super) fn is_foreground(&self) -> bool {
        // SAFETY: Foreground identity is a scalar comparison with this owned handle.
        unsafe { GetForegroundWindow() == self.window }
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        release_capture(self.window);
        // SAFETY: This is the owning UI thread. The box is still live for teardown messages.
        unsafe { DestroyWindow(self.window) };
    }
}

fn release_capture(window: HWND) {
    // SAFETY: Release only when this editor owns the calling thread's mouse capture.
    unsafe {
        if GetCapture() == window {
            ReleaseCapture();
        }
    }
}

fn paint(window: HWND, state: &State) {
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: The editor owns this HWND and the paint structure is live through EndPaint.
    unsafe {
        if BeginPaint(window, &mut ps).is_null() {
            return;
        }
        EndPaint(window, &ps);
    }
    let dirty = ps.rcPaint;
    if dirty.right > dirty.left && dirty.bottom > dirty.top {
        present(window, state, Some(dirty));
    }
}

fn present(window: HWND, state: &State, dirty: Option<RECT>) -> bool {
    let Ok(mut surface) = state.surface.try_borrow_mut() else {
        return false;
    };
    let [width, height] = surface.size();
    let rect = dirty.unwrap_or(RECT {
        right: width,
        bottom: height,
        ..RECT::default()
    });
    if rect.left < 0 || rect.top < 0 || rect.right > width || rect.bottom > height {
        return false;
    }
    draw(state, surface.dc(), rect);
    let toolbar = state.controls().rect();
    let keycaps = state.shortcut_hints().map(|(key, _)| key.rect());
    surface.update_pixels(|pixels, width| {
        for y in rect.top..rect.bottom {
            let row = y as usize * width;
            let opaque_row = (toolbar.top..toolbar.bottom).contains(&y);
            for (x, pixel) in (rect.left..rect.right)
                .zip(&mut pixels[row + rect.left as usize..row + rect.right as usize])
            {
                let opaque_key = (keycaps[0].top..keycaps[0].bottom).contains(&y)
                    && keycaps.iter().any(|key| (key.left..key.right).contains(&x));
                let alpha =
                    if (opaque_row && (toolbar.left..toolbar.right).contains(&x)) || opaque_key {
                        255
                    } else {
                        SCENE_ALPHA
                    };
                let [blue, green, red, _] = *pixel;
                let premultiply = |value: u8| (u16::from(value) * u16::from(alpha) / 255) as u8;
                *pixel = [premultiply(blue), premultiply(green), premultiply(red), alpha];
            }
        }
    });

    let size = SIZE {
        cx: width,
        cy: height,
    };
    let source = POINT::default();
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let info = UPDATELAYEREDWINDOWINFO {
        cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
        hdcSrc: surface.dc(),
        psize: &size,
        pptSrc: &source,
        pblend: &blend,
        dwFlags: ULW_ALPHA | ULW_EX_NORESIZE,
        prcDirty: dirty.as_ref().map_or(std::ptr::null(), std::ptr::from_ref),
        ..UPDATELAYEREDWINDOWINFO::default()
    };
    // SAFETY: The editor HWND and DIB are owned on this UI thread. All pointers in the
    // update describe initialized values that stay live through the synchronous call.
    let presented = unsafe { UpdateLayeredWindowIndirect(window, &info) != 0 };
    #[cfg(test)]
    state.last_present_succeeded.set(presented);
    presented
}

// Layered windows present their own bitmaps. An input update publishes its finished
// pixels directly, since invalidation alone may never produce a paint for that layer.
fn refresh(window: HWND, state: &State, dirty: Option<RECT>) {
    if !present(window, state, dirty) && dirty.is_some() {
        present(window, state, None);
    }
}

fn refresh_panel_move(window: HWND, state: &State, before: Bounds, after: Bounds) {
    if before != after {
        let before = before.rect();
        let after = after.rect();
        refresh(
            window,
            state,
            Some(RECT {
                left: before.left.min(after.left),
                top: before.top.min(after.top),
                right: before.right.max(after.right),
                bottom: before.bottom.max(after.bottom),
            }),
        );
    }
}

fn drag_panel(window: HWND, state: &State, drag: Drag, point: Offset, constrain: bool) {
    let before = state.bounds(drag.panel);
    state.move_to(point, constrain);
    refresh_panel_move(window, state, before, state.bounds(drag.panel));
}

fn draw(state: &State, dc: HDC, dirty: RECT) {
    // SAFETY: The editor owns the off-screen DC and its selected bitmap. All GDI calls
    // borrow initialized rectangles and labels; selected fonts are restored before return.
    unsafe {
        let saved = SaveDC(dc);
        if saved == 0 {
            return;
        }
        IntersectClipRect(dc, dirty.left, dirty.top, dirty.right, dirty.bottom);
        let background = CreateSolidBrush(rgb([15, 22, 27]));
        let panel_brush = CreateSolidBrush(rgb([37, 68, 78]));
        let frame_brush = CreateSolidBrush(rgb([135, 222, 227]));
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, rgb([244, 247, 248]));
        let font = if state.font.is_null() {
            GetStockObject(DEFAULT_GUI_FONT)
        } else {
            state.font
        };
        let prior = SelectObject(dc, font);
        FillRect(dc, &dirty, background);
        let rect = |bounds: Bounds, label: &str| {
            let mut native = bounds.rect();
            FillRect(dc, &native, panel_brush);
            FrameRect(dc, &native, frame_brush);
            let label = wide(label);
            DrawTextW(
                dc,
                label.as_ptr(),
                (label.len() - 1) as i32,
                &mut native,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
        };
        let front = state.front.get();
        for panel in Panel::ALL.into_iter().filter(|&panel| Some(panel) != front).chain(front) {
            rect(state.bounds(panel), panel.label());
        }
        draw_toolbar(dc, state);
        SelectObject(dc, prior);
        RestoreDC(dc, saved);
        for brush in [background, panel_brush, frame_brush] {
            DeleteObject(brush);
        }
    }
}

fn draw_toolbar(dc: HDC, state: &State) {
    let edge = rgb([63, 82, 93]);
    let muted = rgb([181, 195, 203]);
    let white = rgb([244, 247, 248]);
    let orange = rgb([248, 152, 43]);
    let fill = rgb(TOOLBAR_BG);
    let selected_preset = if state.side.get() == Some(Side::Right) {
        4
    } else {
        3
    };
    // SAFETY: The caller owns the live DC and has selected its font. The borrowed stock
    // objects are restored before returning, and drawing consumes local buffers synchronously.
    unsafe {
        let brush = SelectObject(dc, GetStockObject(DC_BRUSH));
        let pen = SelectObject(dc, GetStockObject(DC_PEN));
        SetDCBrushColor(dc, fill);
        SetDCPenColor(dc, edge);
        let frame = state.controls().rect();
        Rectangle(dc, frame.left, frame.top, frame.right, frame.bottom);
        let label = |text: &str, bounds: Bounds, color, alignment| {
            let text = wide(text);
            SetTextColor(dc, color);
            DrawTextW(
                dc,
                text.as_ptr(),
                (text.len() - 1) as i32,
                &mut bounds.rect(),
                alignment | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
        };
        label("Move panels", state.toolbar_bounds(14, 7, 170, 24), white, DT_LEFT);
        label(
            "Drag to move · Shift locks axis",
            state.toolbar_bounds(215, 7, 297, 24),
            muted,
            DT_RIGHT,
        );
        label("Preset", state.toolbar_bounds(14, 39, 52, 32), muted, DT_LEFT);

        let footer = state.toolbar_bounds(14, 80, 498, 1).rect();
        MoveToEx(dc, footer.left, footer.top, null_mut());
        LineTo(dc, footer.right, footer.top);
        for (index, text) in BUTTON_LABELS.into_iter().enumerate() {
            let bounds = state.button(index);
            let RECT {
                left,
                top,
                right,
                bottom,
            } = bounds.rect();
            let enabled = state.button_enabled(index);
            let pressed = state.pressed_button.get() == Some(index);
            let highlighted = pressed || (enabled && state.hovered_button.get() == Some(index));
            let ink = if enabled {
                white
            } else {
                rgb([121, 139, 150])
            };
            let selected = index == selected_preset;
            let segment = matches!(index, 3 | 4);
            let face = if index == 0 {
                if pressed {
                    rgb([218, 119, 31])
                } else if highlighted {
                    rgb([255, 177, 79])
                } else {
                    orange
                }
            } else if pressed {
                rgb([35, 63, 71])
            } else if selected {
                if highlighted {
                    rgb([49, 100, 110])
                } else {
                    rgb([36, 75, 83])
                }
            } else if highlighted {
                rgb([32, 47, 55])
            } else if enabled {
                rgb([23, 33, 42])
            } else {
                fill
            };
            let outline = if index == 0 {
                face
            } else if highlighted {
                rgb([113, 156, 170])
            } else if enabled {
                edge
            } else {
                rgb([48, 61, 69])
            };
            SetDCBrushColor(dc, face);
            SetDCPenColor(dc, outline);
            if segment {
                // The two adjacent preset buttons share one divider.
                Rectangle(dc, left, top, right + i32::from(index == 3), bottom);
            } else {
                let corner = state.px(6);
                let points = [
                    POINT {
                        x: left + corner,
                        y: top,
                    },
                    POINT {
                        x: right - 1,
                        y: top,
                    },
                    POINT {
                        x: right - 1,
                        y: bottom - corner - 1,
                    },
                    POINT {
                        x: right - corner - 1,
                        y: bottom - 1,
                    },
                    POINT {
                        x: left,
                        y: bottom - 1,
                    },
                    POINT {
                        x: left,
                        y: top + corner,
                    },
                ];
                Polygon(dc, points.as_ptr(), points.len() as i32);
            }
            let ink = if index == 0 {
                rgb([21, 24, 27])
            } else if selected {
                rgb([175, 237, 240])
            } else {
                ink
            };
            label(text, bounds, ink, DT_CENTER);
        }
        for ((key, text), (shortcut, action, alignment)) in state
            .shortcut_hints()
            .into_iter()
            .zip([("CTRL+Z", "Undo", DT_LEFT), ("ESC", "Cancel", DT_RIGHT)])
        {
            let rect = key.rect();
            SetDCBrushColor(dc, rgb([15, 13, 10]));
            SetDCPenColor(dc, orange);
            Rectangle(dc, rect.left, rect.top, rect.right, rect.bottom);
            label(shortcut, key, orange, DT_CENTER);
            label(action, text, white, alignment);
        }
        SelectObject(dc, pen);
        SelectObject(dc, brush);
    }
}

/// # Safety
/// Win32 must supply valid message-specific parameters. WM_NCCREATE receives the boxed State
/// retained by Editor until DestroyWindow returns. The callback uses only shared state borrows.
unsafe extern "system" fn procedure(window: HWND, message: u32, w: usize, l: isize) -> isize {
    if message == WM_NCCREATE {
        // SAFETY: The creation structure and its state pointer follow the callback contract.
        unsafe {
            let create = &*(l as *const CREATESTRUCTW);
            SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        return 1;
    }
    // SAFETY: A non-null stored State belongs to the live Editor box on this UI thread.
    let state = unsafe { (GetWindowLongPtrW(window, GWLP_USERDATA) as *const State).as_ref() };
    let Some(state) = state else {
        // SAFETY: Forward the original Win32 parameters.
        return unsafe { DefWindowProcW(window, message, w, l) };
    };
    let point = [l as i16 as i32, (l >> 16) as i16 as i32];
    let redraw_controls = || refresh(window, state, Some(state.controls().rect()));
    match message {
        WM_PAINT => paint(window, state),
        WM_ERASEBKGND => return 1,
        WM_ACTIVATE => {
            if w as u16 != WA_INACTIVE as u16 {
                state.activated.set(true);
            } else if state.activated.get() {
                state.finish(window, Finish::Cancel);
            }
            // SAFETY: Default activation handling assigns keyboard focus to the editor.
            return unsafe { DefWindowProcW(window, message, w, l) };
        }
        WM_LBUTTONDOWN if state.finish.get().is_none() => {
            state.update_hover(window, point);
            if let Some(button) = state.button_at(point) {
                state.pressed_button.set(Some(button));
                // SAFETY: This editor owns its capture during the button gesture.
                unsafe { SetCapture(window) };
                redraw_controls();
            } else if !state.controls().contains(point) && state.begin(point) {
                // SAFETY: This editor owns its capture during the drag.
                unsafe { SetCapture(window) };
                if let Some(drag) = state.drag.get() {
                    refresh(window, state, Some(state.bounds(drag.panel).rect()));
                }
            }
        }
        WM_MOUSEMOVE if state.finish.get().is_none() => {
            if let Some(drag) = state.drag.get() {
                drag_panel(window, state, drag, point, w & MK_SHIFT != 0);
            } else if state.update_hover(window, point) {
                redraw_controls();
            }
        }
        WM_MOUSELEAVE => {
            state.tracking_mouse.set(false);
            if state.hovered_button.take().is_some() && state.finish.get().is_none() {
                redraw_controls();
            }
        }
        WM_LBUTTONUP if state.drag.get().is_some() || state.pressed_button.get().is_some() => {
            let button =
                state.pressed_button.take().filter(|&index| state.button_at(point) == Some(index));
            if let Some(drag) = state.drag.get() {
                drag_panel(window, state, drag, point, w & MK_SHIFT != 0);
                state.complete_drag();
            }
            release_capture(window);
            match button {
                Some(0) => state.finish(window, Finish::Save),
                Some(2) => state.finish(window, Finish::Cancel),
                choice => {
                    match choice {
                        Some(RESET_BUTTON) => state.choose_side(None),
                        Some(3) => state.choose_side(Some(Side::Left)),
                        Some(4) => state.choose_side(Some(Side::Right)),
                        Some(UNDO_BUTTON) => state.undo(),
                        _ => {}
                    }
                    state.update_hover(window, point);
                    if choice.is_some() {
                        refresh(window, state, None);
                    } else {
                        redraw_controls();
                    }
                }
            }
        }
        WM_CAPTURECHANGED | WM_CANCELMODE => {
            if let Some(drag) = state.drag.get() {
                let before = state.bounds(drag.panel);
                state.cancel_drag();
                refresh_panel_move(window, state, before, state.bounds(drag.panel));
            }
            if state.pressed_button.take().is_some() {
                state.hovered_button.set(None);
                redraw_controls();
            }
            if message == WM_CANCELMODE {
                release_capture(window);
            }
        }
        WM_KEYDOWN if is_undo_key(w) => {
            if l & KEY_WAS_DOWN == 0
                && state.finish.get().is_none()
                && state.drag.get().is_none()
                && state.pressed_button.get().is_none()
            {
                state.undo();
                refresh(window, state, None);
            }
        }
        WM_KEYDOWN if w == VK_ESCAPE as usize && l & KEY_WAS_DOWN == 0 => {
            state.finish(window, Finish::Cancel);
        }
        WM_KEYDOWN if w == VK_RETURN as usize && l & KEY_WAS_DOWN == 0 => {
            state.finish(window, Finish::Save);
        }
        WM_CLOSE => state.finish(window, Finish::Cancel),
        // SAFETY: Forward the original Win32 parameters synchronously.
        _ => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    0
}
