//! What every door of the program shares.

use std::sync::{Arc, OnceLock};

use diverge_sdk::daemon::key;

/// The container's own.
#[derive(Default)]
pub struct State {
    /// The agent this Background is of, once it is registered: the one
    /// whose tools it calls, and the one it tells.
    pub agent: OnceLock<key::Agent>,
}

/// The state, shared.
pub type Shared = Arc<State>;
