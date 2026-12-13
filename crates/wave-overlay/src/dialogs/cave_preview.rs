use super::State;
use crate::{compass::paint_quartz_cave, desktop::wide};
use starrupture_assets::minimap::{cave_icon_cancellable, game_paks};
use std::{
    cell::{Cell, RefCell},
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};
use windows_sys::Win32::{
    Foundation::{ERROR_SUCCESS, HWND},
    Graphics::Gdi::*,
    System::Registry::*,
    UI::{
        Controls::DRAWITEMSTRUCT,
        WindowsAndMessaging::{GetDlgItem, KillTimer, SetTimer},
    },
};

pub(super) const NORMAL: i32 = 250;
pub(super) const DEPLETED: i32 = 252;
pub(super) const TIMER: usize = 2;

struct Load {
    cancel: Arc<AtomicBool>,
    thread: JoinHandle<Option<Vec<u8>>>,
}

#[derive(Default)]
pub(super) struct Preview {
    requested: Cell<bool>,
    load: RefCell<Option<Load>>,
    pixels: RefCell<Option<Vec<u8>>>,
}

impl Drop for Preview {
    fn drop(&mut self) {
        if let Some(load) = self.load.get_mut().take() {
            load.cancel.store(true, Ordering::Relaxed);
            let _ = load.thread.join();
        }
    }
}

impl Preview {
    pub(super) fn load_capture_asset(&self, paks: &Path) -> anyhow::Result<()> {
        *self.pixels.borrow_mut() = Some(cave_icon_cancellable(paks, || false)?);
        Ok(())
    }

    pub(super) fn request(&self, state: &State) {
        if state.context.diagnostic || self.requested.replace(true) {
            return;
        }
        let connection = state.context.connection.borrow();
        let paks =
            connection.running().then(|| game_paks(Path::new(connection.location()))).flatten();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        if let Ok(thread) =
            thread::Builder::new().name("cave-icon-preview".into()).spawn(move || {
                let paks = paks.or_else(installed_paks)?;
                cave_icon_cancellable(&paks, || cancelled.load(Ordering::Relaxed)).ok()
            })
        {
            *self.load.borrow_mut() = Some(Load {
                cancel,
                thread,
            });
            // SAFETY: This timer belongs to the live settings dialog and runs on its UI thread.
            unsafe { SetTimer(state.window.get(), TIMER, 75, None) };
        }
    }

    pub(super) fn poll(&self, window: HWND) {
        let mut load = self.load.borrow_mut();
        if load.as_ref().is_some_and(|load| !load.thread.is_finished()) {
            return;
        }
        *self.pixels.borrow_mut() = load.take().and_then(|load| load.thread.join().ok().flatten());
        // SAFETY: The timer and child handles belong to this dialog. No rectangle is borrowed.
        unsafe {
            KillTimer(window, TIMER);
            for id in [NORMAL, DEPLETED] {
                InvalidateRect(GetDlgItem(window, id), null(), 0);
            }
        }
    }

    pub(super) fn draw(&self, item: &DRAWITEMSTRUCT) {
        let rect = item.rcItem;
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        if !(5..=256).contains(&width) || !(5..=256).contains(&height) {
            return;
        }
        let mut swatch = [21, 17, 13, 255].repeat((width * height) as usize);
        if let Some(icon) = self.pixels.borrow().as_deref() {
            paint_quartz_cave(
                &mut swatch,
                width,
                [width / 2, height / 2],
                icon,
                width.min(height) - 4,
                item.CtlID == DEPLETED as u32,
            );
        }
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width;
        info.bmiHeader.biHeight = -height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        // SAFETY: The draw item's DC is borrowed. The header and packed top-down pixels stay
        // initialized and live through the synchronous blit.
        unsafe {
            StretchDIBits(
                item.hDC,
                rect.left,
                rect.top,
                width,
                height,
                0,
                0,
                width,
                height,
                swatch.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
    }
}

fn installed_paks() -> Option<PathBuf> {
    let key = wide(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Steam App 1631270");
    let name = wide("InstallLocation");
    let mut value = [0u16; 2048];
    let mut bytes = size_of_val(&value) as u32;
    // SAFETY: The names are terminated and the output buffer has the supplied byte capacity.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let end = value.iter().position(|&ch| ch == 0)?;
    let path = PathBuf::from(OsString::from_wide(&value[..end]));
    path.is_absolute().then(|| path.join("StarRupture").join("Content").join("Paks"))
}
