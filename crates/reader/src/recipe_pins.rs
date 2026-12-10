//! Per-save-folder recipe choices. Never persists research amounts or game state.
mod diagnostics;
mod getter;
mod identity;
mod storage;
pub use diagnostics::self_test;
pub(crate) use identity::{Binding, session_role};
pub(crate) use storage::Remembered;
