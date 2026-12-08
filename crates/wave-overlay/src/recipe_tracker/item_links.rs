//! Owned click targets shaped to the visible pin icons.
use super::*;
use std::cell::Cell;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;

pub(super) const MESSAGE: u32 = WM_APP + 0x94;
pub(crate) const CLASS: &str = "StarRupturePinItemLinks";

#[derive(PartialEq, Eq)]
pub(super) struct Link {
    pub bounds: [i32; 4],
    pub item: String,
}

struct State {
    owner: HWND,
    game: Cell<HWND>,
    codex: Cell<HWND>,
    links: RefCell<Vec<Link>>,
    pressed: RefCell<Option<String>>,
    pending: RefCell<Option<String>>,
}

impl State {
    fn interactive(&self) -> bool {
        // SAFETY: This borrows the current foreground handle for comparison only.
        let foreground = unsafe { GetForegroundWindow() };
        !foreground.is_null()
            && (foreground == self.codex.get()
                || (foreground == self.game.get() && super::mouse::cursor_visible()))
    }

    fn clicked_item(&self, window: HWND, l: isize) -> Option<String> {
        let mut point = POINT {
            x: l as i16 as i32,
            y: (l >> 16) as i16 as i32,
        };
        // SAFETY: The initialized POINT is a synchronous local output for the owned HWND.
        if unsafe { ClientToScreen(window, &mut point) } == 0 {
            return None;
        }
        self.links.borrow().iter().find_map(|link| {
            let [left, top, right, bottom] = link.bounds;
            ((left..right).contains(&point.x) && (top..bottom).contains(&point.y))
                .then(|| link.item.clone())
        })
    }
}

/// # Safety
/// Windows supplies the documented message arguments. The layer retains its boxed
/// State until this owned HWND finishes destruction.
unsafe extern "system" fn procedure(window: HWND, message: u32, w: usize, l: isize) -> isize {
    if message == WM_NCCREATE {
        // SAFETY: Windows provides CREATESTRUCTW for this callback; the layer owns its State.
        unsafe {
            let creation = &*(l as *const CREATESTRUCTW);
            SetWindowLongPtrW(window, GWLP_USERDATA, creation.lpCreateParams as isize);
        }
        return 1;
    }
    // SAFETY: Only this class stores its layer-owned State in the HWND.
    let state = unsafe { (GetWindowLongPtrW(window, GWLP_USERDATA) as *const State).as_ref() };
    if let Some(state) = state {
        match message {
            WM_NCHITTEST => {
                return if state.interactive() {
                    HTCLIENT as isize
                } else {
                    HTTRANSPARENT as isize
                };
            }
            WM_MOUSEACTIVATE => return MA_NOACTIVATE as isize,
            WM_LBUTTONDOWN => {
                if state.interactive() {
                    *state.pressed.borrow_mut() = state.clicked_item(window, l);
                    let mut tracking = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: window,
                        dwHoverTime: 0,
                    };
                    // SAFETY: The initialized request references the owned click window and remains writable for the call.
                    unsafe { TrackMouseEvent(&mut tracking) };
                }
                return 0;
            }
            WM_LBUTTONUP => {
                let pressed = state.pressed.borrow_mut().take();
                if state.interactive()
                    && let Some(item) = pressed
                    && state.clicked_item(window, l).as_ref() == Some(&item)
                {
                    *state.pending.borrow_mut() = Some(item);
                    // SAFETY: The owner is our UI HWND; only the event ID crosses the queue.
                    unsafe { PostMessageW(state.owner, MESSAGE, 0, 0) };
                }
                return 0;
            }
            WM_MOUSELEAVE | WM_CANCELMODE => {
                state.pressed.borrow_mut().take();
                return 0;
            }
            _ => {}
        }
    }
    // SAFETY: Windows still owns all arguments during default processing.
    unsafe { DefWindowProcW(window, message, w, l) }
}

pub(super) struct Layer {
    hwnd: HWND,
    state: Box<State>,
    anchor: HWND,
}

impl Layer {
    pub fn new(owner: HWND) -> Result<Self> {
        let name = wide(CLASS);
        let state = Box::new(State {
            owner,
            game: Cell::new(std::ptr::null_mut()),
            codex: Cell::new(std::ptr::null_mut()),
            links: RefCell::new(Vec::new()),
            pressed: RefCell::new(None),
            pending: RefCell::new(None),
        });
        // SAFETY: Class strings live throughout registration and window creation. The boxed
        // callback state remains stable and only this UI thread owns the HWND.
        let hwnd = unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: module,
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_HAND),
                lpszClassName: name.as_ptr(),
                ..Default::default()
            };
            RegisterClassW(&class);
            CreateWindowExW(
                crate::stacking::EXTENDED_STYLE & !WS_EX_TRANSPARENT,
                name.as_ptr(),
                name.as_ptr(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                module,
                (&*state as *const State).cast(),
            )
        };
        ensure!(!hwnd.is_null(), "Pin item click window");
        let layer = Self {
            hwnd,
            state,
            anchor: std::ptr::null_mut(),
        };
        // SAFETY: hwnd is the newly created, owned layered window. The attributes are scalars.
        let alpha_set = unsafe { SetLayeredWindowAttributes(hwnd, 0, 1, LWA_ALPHA) } != 0;
        ensure!(alpha_set, "Pin item click transparency");
        Ok(layer)
    }

    pub fn owns(&self, window: HWND) -> bool {
        self.hwnd == window
    }

    pub fn hide(&self) {
        self.state.pressed.borrow_mut().take();
        self.state.pending.borrow_mut().take();
        // SAFETY: The layer owns this click window.
        unsafe { ShowWindow(self.hwnd, SW_HIDE) };
    }

    pub fn disable(&self) {
        self.state.links.borrow_mut().clear();
        self.hide();
    }

    pub fn take_item(&self) -> Option<String> {
        let item = self.state.pending.borrow_mut().take()?;
        self.state.interactive().then_some(item)
    }

    pub fn follow(&self) {
        if self.state.interactive() && !self.state.links.borrow().is_empty() {
            crate::stacking::follow_companion(self.hwnd, self.anchor, self.state.game.get());
        } else {
            self.hide();
        }
    }

    pub fn show(&mut self, game: HWND, codex: HWND, anchor: HWND, links: Vec<Link>) -> Result<()> {
        self.state.game.set(game);
        self.state.codex.set(codex);
        self.anchor = anchor;
        if links.is_empty() {
            self.disable();
            return Ok(());
        }
        if *self.state.links.borrow() != links {
            self.hide();
            self.state.links.borrow_mut().clear();
            let left = links.iter().map(|link| link.bounds[0]).min().unwrap();
            let top = links.iter().map(|link| link.bounds[1]).min().unwrap();
            let right = links.iter().map(|link| link.bounds[2]).max().unwrap();
            let bottom = links.iter().map(|link| link.bounds[3]).max().unwrap();
            // SAFETY: All regions are owned locally until SetWindowRgn transfers ownership.
            // The layer is hidden while its position and exact clickable shape are updated.
            let positioned = unsafe {
                let region = CreateRectRgn(0, 0, 0, 0);
                if region.is_null() {
                    false
                } else {
                    let mut valid = true;
                    for link in &links {
                        let [x, y, r, b] = link.bounds;
                        let tile = CreateRectRgn(x - left, y - top, r - left, b - top);
                        if tile.is_null() {
                            valid = false;
                            break;
                        }
                        valid = CombineRgn(region, region, tile, RGN_OR) != 0;
                        DeleteObject(tile);
                        if !valid {
                            break;
                        }
                    }
                    if valid
                        && SetWindowPos(
                            self.hwnd,
                            std::ptr::null_mut(),
                            left,
                            top,
                            right - left,
                            bottom - top,
                            SWP_NOACTIVATE | SWP_NOZORDER,
                        ) != 0
                        && SetWindowRgn(self.hwnd, region, 0) != 0
                    {
                        true
                    } else {
                        DeleteObject(region);
                        false
                    }
                }
            };
            ensure!(positioned, "Pin item click bounds");
            *self.state.links.borrow_mut() = links;
        }
        self.follow();
        Ok(())
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        // SAFETY: The boxed callback state outlives its owned HWND.
        unsafe { DestroyWindow(self.hwnd) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_item_tiles_are_in_the_click_region() {
        let mut layer = Layer::new(std::ptr::null_mut()).unwrap();
        layer
            .show(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                vec![
                    Link {
                        bounds: [40, 20, 56, 36],
                        item: "first".into(),
                    },
                    Link {
                        bounds: [40, 50, 56, 66],
                        item: "second".into(),
                    },
                ],
            )
            .unwrap();
        // SAFETY: The click layer owns its HWND, the local region is deleted below, and
        // all point tests use scalar coordinates relative to that window.
        let (first, gap, second) = unsafe {
            let region = CreateRectRgn(0, 0, 0, 0);
            assert!(!region.is_null());
            let shape = GetWindowRgn(layer.hwnd, region);
            let hits =
                [PtInRegion(region, 8, 8), PtInRegion(region, 8, 22), PtInRegion(region, 8, 38)];
            DeleteObject(region);
            assert_eq!(shape, COMPLEXREGION);
            (hits[0], hits[1], hits[2])
        };
        assert!(first != 0 && gap == 0 && second != 0);
        assert_eq!(layer.state.clicked_item(layer.hwnd, 8 | (38 << 16)).as_deref(), Some("second"));
        layer.disable();
        assert!(layer.state.clicked_item(layer.hwnd, 8 | (38 << 16)).is_none());
    }
}
