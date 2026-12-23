//! What every door of the program shares.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use diverge_sdk::container_proxy::inside::Client;
use diverge_sdk::civilization::key;
use tokio::sync::{Notify, oneshot};

use crate::calls::Calls;
use crate::store::Store;

/// The container's own: its client of the proxy beside it, the civilization
/// it calls its agent's tools through, its database, and the calls in
/// progress.
#[derive(Default)]
pub struct State {
    /// The proxy, as one client: the civilization and Postgres.
    pub client: Client,
    /// The civilization: the agent's tools, and the agent.
    pub calls: Calls,
    /// The jobs, and their results.
    pub store: Store,
    /// The agent this Background is of, once it is registered: the one
    /// whose tools it calls, and the one it tells.
    pub agent: OnceLock<key::Agent>,
    /// The calls in progress, by job: what stops each.
    pub running: Mutex<HashMap<u64, oneshot::Sender<()>>>,
    /// Told when a job is made or deleted, so that whatever waits for
    /// the next job to come due looks again.
    pub wake: Notify,
}

impl State {
    /// The agent this Background is of. Before its registration, none.
    pub fn agent(&self) -> Result<&key::Agent, String> {
        self.agent.get().ok_or_else(|| "this Background is not registered yet".to_string())
    }
}

/// The state, shared.
pub type Shared = Arc<State>;

/// A Background for a test: its civilization is `fake`, and its database is
/// a new one. Nothing without `BACKGROUND_TEST_POSTGRES`: see
/// [`fresh`](crate::store::fresh).
#[cfg(test)]
pub async fn faked(fake: &Arc<crate::calls::fake::Fake>, what: &str) -> Option<Shared> {
    let url = crate::store::fresh(what).await?;
    let state = Arc::new(State { calls: Calls::of(fake.clone()), store: Store::at(url), ..State::default() });
    state.agent.set(serde_json::from_value(serde_json::json!({ "template": "9f2c", "index": 0, "name": "alice" })).expect("an agent")).expect("set once");
    Some(state)
}
