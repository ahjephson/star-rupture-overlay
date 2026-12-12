//! Scripted Store responses for native dialog unit tests.
use super::*;
use std::cell::{Cell, RefCell};

thread_local! {
    static CURRENT: RefCell<Option<Rc<Fixture>>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy)]
pub(crate) enum CheckResponse {
    Current,
    Available(InstallResponse),
    Cancelled,
    Error,
    StartError,
}

#[derive(Clone, Copy)]
pub(crate) enum InstallResponse {
    State(StorePackageUpdateState),
    Error,
    StartError,
}

pub(crate) struct Fixture {
    pub(crate) response: Cell<CheckResponse>,
    pub(crate) ready: Cell<bool>,
    pub(crate) checks: Cell<usize>,
    pub(crate) installs: Cell<usize>,
    pub(crate) listings: Cell<usize>,
}

pub(crate) struct Guard(pub(crate) Rc<Fixture>);

impl Guard {
    pub(crate) fn new(response: CheckResponse) -> Self {
        let fixture = Rc::new(Fixture {
            response: Cell::new(response),
            ready: Cell::new(false),
            checks: Cell::new(0),
            installs: Cell::new(0),
            listings: Cell::new(0),
        });
        CURRENT.with_borrow_mut(|current| {
            assert!(current.is_none());
            *current = Some(Rc::clone(&fixture));
        });
        Self(fixture)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        CURRENT.with_borrow_mut(|current| *current = None);
    }
}

pub(super) fn active() -> bool {
    CURRENT.with_borrow(Option::is_some)
}

pub(super) fn open_listing() -> bool {
    CURRENT.with_borrow(|current| {
        current.as_ref().is_some_and(|fixture| {
            fixture.listings.set(fixture.listings.get() + 1);
            true
        })
    })
}

pub(super) fn start_check() -> Option<Result<Check>> {
    CURRENT.with_borrow(|current| {
        let fixture = current.as_ref()?;
        let response = fixture.response.get();
        fixture.checks.set(fixture.checks.get() + 1);
        fixture.ready.set(false);
        Some(match response {
            CheckResponse::StartError => Err(anyhow::anyhow!("fake Store check start failed")),
            _ => Ok(Check {
                fixture: Rc::clone(fixture),
                response,
            }),
        })
    })
}

pub(super) struct Check {
    fixture: Rc<Fixture>,
    response: CheckResponse,
}

impl Check {
    pub(super) fn poll(&self) -> Option<Result<CheckOutcome>> {
        self.fixture.ready.get().then(|| match self.response {
            CheckResponse::Current => Ok(CheckOutcome::Current),
            CheckResponse::Available(response) => {
                Ok(CheckOutcome::Available(Available(AvailableSource::Fake(response))))
            }
            CheckResponse::Cancelled => Ok(CheckOutcome::Cancelled),
            CheckResponse::Error => Err(anyhow::anyhow!("fake Store check failed")),
            CheckResponse::StartError => unreachable!("failed checks never start"),
        })
    }
}

pub(super) fn start_install(response: InstallResponse) -> Result<Installation> {
    CURRENT.with_borrow(|current| {
        let fixture = current.as_ref().expect("a fake update belongs to an active fixture");
        fixture.installs.set(fixture.installs.get() + 1);
        fixture.ready.set(false);
        match response {
            InstallResponse::StartError => Err(anyhow::anyhow!("fake Store install start failed")),
            _ => Ok(Installation {
                fixture: Rc::clone(fixture),
                response,
            }),
        }
    })
}

pub(super) struct Installation {
    fixture: Rc<Fixture>,
    response: InstallResponse,
}

impl Installation {
    pub(super) fn poll(&self) -> Option<Result<bool>> {
        self.fixture.ready.get().then(|| match self.response {
            InstallResponse::State(status) => installed_state(status),
            InstallResponse::Error => Err(anyhow::anyhow!("fake Store install failed")),
            InstallResponse::StartError => unreachable!("failed installations never start"),
        })
    }
}
