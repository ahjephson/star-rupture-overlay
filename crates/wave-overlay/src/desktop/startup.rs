//! Selects the Windows logon registration for the current installation.
use super::{set_startup, startup_command, startup_value};
use anyhow::{Context, Result, bail};
use std::path::Path;
use windows::{
    ApplicationModel::{IStartupTaskStatics, StartupTask, StartupTaskState},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::{HSTRING, Interface, Type, factory},
};
use windows_sys::Win32::{
    Foundation::ERROR_INSUFFICIENT_BUFFER, Storage::Packaging::Appx::GetCurrentPackageFullName,
};

pub(super) fn has_package_identity() -> bool {
    let mut length = 0;
    // SAFETY: The length is writable and a null buffer requests its required size.
    unsafe {
        GetCurrentPackageFullName(&mut length, std::ptr::null_mut()) == ERROR_INSUFFICIENT_BUFFER
    }
}

pub(crate) enum Registration {
    Portable(Option<Vec<u16>>),
    Packaged(StartupTaskState),
}

impl Registration {
    pub(crate) fn read() -> Result<Self> {
        if has_package_identity() {
            with_task(|task| Ok(task.State()?)).map(Self::Packaged)
        } else {
            startup_value().map(Self::Portable)
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        match self {
            Self::Portable(command) => command.is_some(),
            Self::Packaged(state) => task_enabled(*state),
        }
    }

    pub(crate) fn set_enabled(&self, enabled: bool, config: Option<&Path>) -> Result<()> {
        match self {
            Self::Portable(_) => {
                let command = enabled.then(|| startup_command(config)).transpose()?;
                set_startup(command.as_deref())
            }
            Self::Packaged(_) => set_task_enabled(enabled),
        }
    }

    pub(crate) fn restore(&self) -> Result<()> {
        match self {
            Self::Portable(command) => set_startup(command.as_deref()),
            Self::Packaged(_) => set_task_enabled(self.enabled()),
        }
    }
}

fn task_enabled(state: StartupTaskState) -> bool {
    matches!(state, StartupTaskState::Enabled | StartupTaskState::EnabledByPolicy)
}

fn check_task_state(state: StartupTaskState, enabled: bool) -> Result<()> {
    if task_enabled(state) == enabled {
        return Ok(());
    }
    match state {
        StartupTaskState::DisabledByUser => {
            bail!("Turn on StarRupture Overlay in Windows Settings under Apps > Startup.")
        }
        StartupTaskState::DisabledByPolicy | StartupTaskState::EnabledByPolicy => {
            bail!("A Windows policy controls whether StarRupture Overlay starts at sign-in.")
        }
        _ => bail!("Windows did not change the startup setting."),
    }
}

fn set_task_enabled(enabled: bool) -> Result<()> {
    with_task(move |task| {
        let state = if enabled {
            task.RequestEnableAsync()?.join()?
        } else {
            task.Disable()?;
            task.State()?
        };
        check_task_state(state, enabled)
    })
}

struct RuntimeApartment;
impl Drop for RuntimeApartment {
    fn drop(&mut self) {
        // SAFETY: This guard is dropped on the same thread as successful initialization.
        unsafe { RoUninitialize() };
    }
}

fn with_task<T: Send + 'static>(
    operation: impl FnOnce(StartupTask) -> Result<T> + Send + 'static,
) -> Result<T> {
    // The packaged desktop API needs no consent window. Wait for its local operation on a
    // separate MTA so completion does not depend on the Settings thread dispatching COM calls.
    std::thread::Builder::new()
        .name("packaged-startup".into())
        .spawn(move || {
            // SAFETY: This new thread has no existing COM apartment.
            unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
            let _apartment = RuntimeApartment;
            // A new apartment is created for each worker. Keep its factory local, just as
            // Store updates do, so no later worker can pick up a factory from an old apartment.
            let factory = factory::<StartupTask, IStartupTaskStatics>()?;
            let task_id = HSTRING::from("StarRuptureOverlayStartup");
            let mut result = std::ptr::null_mut();
            // SAFETY: The live factory borrows the HSTRING handle for this call and writes an
            // owned async operation on success, which from_abi takes over.
            let pending: windows_future::IAsyncOperation<StartupTask> = unsafe {
                (factory.vtable().GetAsync)(
                    factory.as_raw(),
                    std::mem::transmute_copy(&task_id),
                    &mut result,
                )
                .ok()?;
                Type::from_abi(result)?
            };
            operation(pending.join()?)
        })
        .context("Could not start the Windows startup task worker")?
        .join()
        .map_err(|_| anyhow::anyhow!("The Windows startup task worker stopped unexpectedly"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packaged_startup_reports_windows_overrides() {
        assert!(check_task_state(StartupTaskState::Enabled, true).is_ok());
        assert!(check_task_state(StartupTaskState::Disabled, false).is_ok());
        assert!(check_task_state(StartupTaskState::DisabledByUser, false).is_ok());
        assert!(check_task_state(StartupTaskState::DisabledByUser, true).is_err());
        assert!(check_task_state(StartupTaskState::DisabledByPolicy, true).is_err());
        assert!(check_task_state(StartupTaskState::EnabledByPolicy, true).is_ok());
        assert!(check_task_state(StartupTaskState::EnabledByPolicy, false).is_err());
    }
}
