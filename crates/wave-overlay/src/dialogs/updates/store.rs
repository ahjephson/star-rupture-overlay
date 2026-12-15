//! Microsoft Store update calls stay on the overlay's window thread.
#[cfg(test)]
pub(super) mod fake;
use super::CHECK_LIMIT;
use crate::desktop;
use anyhow::{Result, bail};
use std::{
    rc::Rc,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Instant,
};
use windows::{
    Services::Store::{
        IStoreContextStatics, StoreContext, StorePackageUpdate, StorePackageUpdateResult,
        StorePackageUpdateState, StorePackageUpdateStatus,
    },
    Win32::{
        Foundation::HWND as StoreHwnd,
        System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize},
        UI::Shell::IInitializeWithWindow,
    },
    core::{Interface, Type, factory},
};
use windows_collections::IVectorView;
use windows_future::{AsyncStatus, IAsyncOperation, IAsyncOperationWithProgress};
use windows_sys::Win32::{
    Foundation::{ERROR_SUCCESS, HWND},
    Storage::Packaging::Appx::{
        GetCurrentPackageFullName, GetStagedPackageOrigin, PACKAGE_FULL_NAME_MAX_LENGTH,
        PackageOrigin_Store, PackageOrigin_Unknown,
    },
};

static CHECKING: AtomicBool = AtomicBool::new(false);
const LISTING: &str = "ms-windows-store://pdp/?productid=9NH3C15FBCF4";

pub(crate) fn is_store_install() -> bool {
    #[cfg(test)]
    if fake::active() {
        return true;
    }
    static IS_STORE: OnceLock<bool> = OnceLock::new();
    *IS_STORE.get_or_init(|| {
        let mut full_name = [0u16; PACKAGE_FULL_NAME_MAX_LENGTH as usize + 1];
        let mut length = full_name.len() as u32;
        let mut origin = PackageOrigin_Unknown;
        // SAFETY: Both outputs are live, and length describes the entire UTF-16 buffer.
        // The second call only reads the full name after Windows successfully wrote it.
        unsafe {
            GetCurrentPackageFullName(&mut length, full_name.as_mut_ptr()) == ERROR_SUCCESS
                && GetStagedPackageOrigin(full_name.as_ptr(), &mut origin) == ERROR_SUCCESS
                && origin == PackageOrigin_Store
        }
    })
}

pub(crate) fn open_listing(window: HWND) -> Result<()> {
    #[cfg(test)]
    if fake::open_listing() {
        return Ok(());
    }
    desktop::open(window, LISTING)
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: The Rc-owned session stays on the window thread. This balances its
        // successful RoInitialize after its StoreContext and operations are released.
        unsafe { RoUninitialize() };
    }
}

fn new_store_context() -> windows::core::Result<StoreContext> {
    // The projected GetDefault caches its factory for the entire process. Load it inside
    // this apartment so later sessions cannot reuse an interface from an unloaded Store DLL.
    let factory = factory::<StoreContext, IStoreContextStatics>()?;
    let mut result = std::ptr::null_mut();
    // SAFETY: The factory owns the live IStoreContextStatics interface. GetDefault writes an
    // owned StoreContext reference on success, which from_abi takes over.
    unsafe {
        (factory.vtable().GetDefault)(factory.as_raw(), &mut result).ok()?;
        Type::from_abi(result)
    }
}

struct Session {
    context: StoreContext,
    _apartment: Apartment,
}

impl Session {
    fn new(window: HWND) -> Result<Rc<Self>> {
        // SAFETY: Called on the window thread with its live owner HWND, and the apartment
        // guard only exists after successful initialization on this same thread.
        unsafe { RoInitialize(RO_INIT_SINGLETHREADED)? };
        let apartment = Apartment;
        let context = new_store_context()?;
        let owner = context.cast::<IInitializeWithWindow>()?;
        // SAFETY: The caller owns the window for this Store operation. Store UI, if any,
        // is parented to it, and the context is never passed to another thread.
        unsafe { owner.Initialize(StoreHwnd(window))? };
        Ok(Rc::new(Self {
            context,
            _apartment: apartment,
        }))
    }
}

struct CheckSlot;

impl Drop for CheckSlot {
    fn drop(&mut self) {
        CHECKING.store(false, Relaxed);
    }
}

struct NativeCheck {
    operation: IAsyncOperation<IVectorView<StorePackageUpdate>>,
    session: Rc<Session>,
    deadline: Instant,
    _slot: CheckSlot,
}

impl NativeCheck {
    pub(super) fn start(window: HWND) -> Result<Option<Self>> {
        if CHECKING.swap(true, Relaxed) {
            return Ok(None);
        }
        let slot = CheckSlot;
        let session = Session::new(window)?;
        let operation = session.context.GetAppAndOptionalStorePackageUpdatesAsync()?;
        Ok(Some(Self {
            operation,
            session,
            deadline: Instant::now() + CHECK_LIMIT,
            _slot: slot,
        }))
    }

    fn poll(&self) -> Option<Result<CheckOutcome>> {
        let status = match self.operation.Status() {
            Ok(status) => status,
            Err(error) => return Some(Err(error.into())),
        };
        if status == AsyncStatus::Started {
            return (Instant::now() >= self.deadline)
                .then(|| Err(anyhow::anyhow!("Microsoft Store update check timed out")));
        }
        if status == AsyncStatus::Canceled {
            return Some(Ok(CheckOutcome::Cancelled));
        }
        Some((|| {
            let packages = self.operation.GetResults()?;
            if packages.Size()? == 0 {
                Ok(CheckOutcome::Current)
            } else {
                Ok(CheckOutcome::Available(Available(AvailableSource::Native {
                    packages,
                    session: Rc::clone(&self.session),
                })))
            }
        })())
    }
}

impl Drop for NativeCheck {
    fn drop(&mut self) {
        if matches!(self.operation.Status(), Ok(AsyncStatus::Started)) {
            let _ = self.operation.Cancel();
        }
    }
}

pub(super) struct Check(CheckSource);

enum CheckSource {
    Native(NativeCheck),
    #[cfg(test)]
    Fake(fake::Check),
}

pub(super) enum CheckOutcome {
    Current,
    Cancelled,
    Available(Available),
}

impl Check {
    pub(super) fn start(window: HWND) -> Result<Option<Self>> {
        #[cfg(test)]
        if let Some(result) = fake::start_check() {
            return result.map(|check| Some(Self(CheckSource::Fake(check))));
        }
        Ok(NativeCheck::start(window)?.map(|check| Self(CheckSource::Native(check))))
    }

    pub(super) fn poll(&self) -> Option<Result<CheckOutcome>> {
        match &self.0 {
            CheckSource::Native(check) => check.poll(),
            #[cfg(test)]
            CheckSource::Fake(check) => check.poll(),
        }
    }
}

pub(crate) struct Available(AvailableSource);

enum AvailableSource {
    Native {
        packages: IVectorView<StorePackageUpdate>,
        session: Rc<Session>,
    },
    #[cfg(test)]
    Fake(fake::InstallResponse),
}

impl Available {
    pub(super) fn install(&self) -> Result<Installation> {
        match &self.0 {
            AvailableSource::Native {
                packages,
                session,
            } => {
                let operation =
                    session.context.RequestDownloadAndInstallStorePackageUpdatesAsync(packages)?;
                Ok(Installation(InstallationSource::Native {
                    operation,
                    _session: Rc::clone(session),
                }))
            }
            #[cfg(test)]
            AvailableSource::Fake(response) => fake::start_install(*response)
                .map(|installation| Installation(InstallationSource::Fake(installation))),
        }
    }
}

pub(super) struct Installation(InstallationSource);

enum InstallationSource {
    Native {
        operation: IAsyncOperationWithProgress<StorePackageUpdateResult, StorePackageUpdateStatus>,
        _session: Rc<Session>,
    },
    #[cfg(test)]
    Fake(fake::Installation),
}

impl Installation {
    pub(super) fn poll(&self) -> Option<Result<bool>> {
        let operation = match &self.0 {
            InstallationSource::Native {
                operation,
                ..
            } => operation,
            #[cfg(test)]
            InstallationSource::Fake(installation) => return installation.poll(),
        };
        match operation.Status() {
            Ok(AsyncStatus::Started) => None,
            Ok(AsyncStatus::Canceled) => Some(Ok(false)),
            Ok(_) => Some((|| installed_state(operation.GetResults()?.OverallState()?))()),
            Err(error) => Some(Err(error.into())),
        }
    }
}

fn installed_state(status: StorePackageUpdateState) -> Result<bool> {
    match status {
        StorePackageUpdateState::Completed => Ok(true),
        StorePackageUpdateState::Canceled => Ok(false),
        _ => bail!("Microsoft Store update did not complete ({})", status.0),
    }
}

#[cfg(test)]
mod native_tests {
    use super::*;

    #[test]
    #[ignore = "requires the native Windows Store runtime"]
    fn repeatedly_loads_store_context_in_fresh_apartments() {
        let results = std::thread::spawn(|| {
            (0..8)
                .map(|_| {
                    // SAFETY: Each iteration balances initialization on this dedicated thread
                    // and releases the Store context before leaving the apartment.
                    unsafe { RoInitialize(RO_INIT_SINGLETHREADED).unwrap() };
                    let _apartment = Apartment;
                    new_store_context().map(drop).map_err(|error| error.code())
                })
                .collect::<Vec<_>>()
        })
        .join()
        .unwrap();
        assert!(results.iter().all(Result::is_ok), "{results:?}");
    }
}
