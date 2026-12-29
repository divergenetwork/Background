//! The civilization, as the tool reaches it: one connection, kept.
//!
//! The proxy beside the program carries the civilization's whole protocol
//! over one WebSocket, and any number of requests share it, each a
//! scope of its own. So the connection is dialled once and kept, and
//! not once for every call.

use std::future::Future;

use diverge_sdk::container_proxy::inside::Client;
use diverge_sdk::wire::client::handle::Handle;
use tokio::sync::Mutex;

/// The connection to the civilization: dialled on first use, and again when
/// an ask finds it gone.
#[derive(Default)]
pub struct Civilization {
    handle: Mutex<Option<Handle>>,
}

impl Civilization {
    /// The connection held, or a new one dialled. One dial at a time:
    /// callers that find none wait for the one that is dialling, and
    /// share what it made.
    async fn handle(&self, client: &Client) -> Result<Handle, String> {
        let mut held = self.handle.lock().await;
        if let Some(handle) = held.as_ref() {
            return Ok(handle.clone());
        }
        let handle = client.civilization().await.map_err(|error| format!("the civilization could not be reached: {error}"))?;
        *held = Some(handle.clone());
        Ok(handle)
    }

    /// Ask the civilization `what`: `ask`, handed the connection. The
    /// rules:
    ///
    /// 1. **A refusal is respected**: it is the answer, and is not asked
    ///    again.
    /// 2. **What failed is asked once more**, on the same connection.
    /// 3. **What was lost is asked once more, on a new connection.**
    /// 4. **The second answer is the last**, whatever it is.
    pub async fn ask<T, F, O>(&self, client: &Client, what: &str, ask: F) -> Result<T, String>
    where
        F: Fn(Handle) -> O,
        O: Future<Output = Result<T, Failure>>,
    {
        let mut asked = ask(self.handle(client).await?).await;
        if let Err(failure) = &asked
            && failure.is_asked_again()
        {
            if matches!(failure, Failure::Lost(_)) {
                *self.handle.lock().await = None;
            }
            asked = ask(self.handle(client).await?).await;
        }
        asked.map_err(|failure| match failure {
            Failure::Refused(why) => format!("{what} was refused: {why}"),
            Failure::Failed(why) | Failure::Lost(why) => format!("{what} could not be asked of the civilization: {why}"),
        })
    }
}

/// Why a request was not done.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// The civilization's answer is no: not authorized, or no such agent.
    Refused(String),
    /// Something went wrong over there: the authorizer gave no answer, or
    /// the civilization failed.
    Failed(String),
    /// No answer came back: the connection is gone.
    Lost(String),
}

impl Failure {
    /// Whether what failed so is asked once more: anything but a refusal.
    pub fn is_asked_again(&self) -> bool {
        !matches!(self, Failure::Refused(_))
    }
}
