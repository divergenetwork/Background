//! The civilization, as this tool asks of it: a tool called as its agent,
//! and its agent told something.
//!
//! The rules:
//!
//! 1. **A call is made as the agent.** The tool connects to the civilization
//!    as the agent it is of, and the civilization serves the call exactly as
//!    it serves one the agent's own container makes: from the tools
//!    the agent has, by the names the agent sees them by, logged as
//!    the agent's.
//! 2. **A connection is one call's.** It is opened for the call and
//!    closed after it, whatever becomes of the call. The civilization holds
//!    the agent's container up for as long as one is open.
//! 3. **A call has one end**: what the tool answered, or why there is
//!    no answer. Both are content, and the second is an error.
//! 4. **A call that is stopped has no end.** Its connection is closed,
//!    which ends the call at the civilization, and nothing is answered.
//! 5. **No call is given up on.** It lasts until the tool answers, the
//!    civilization ends it, or it is stopped.
//! 6. **An agent is told something by a message**, as a chat message
//!    from anyone is: one that is not running is started by it.
//! 7. **Each request says why it is made**, and of which job.
//! 8. **A request refused is not made again**; one that failed, or got no
//!    answer from the authorizer, is, once.

use diverge_sdk::container_proxy::inside::Client;
use diverge_sdk::civilization::endpoints::agents::{connect, message};
use diverge_sdk::civilization::{key, reference};
use rmcp::model::{CallToolRequestParams, ContentBlock, JsonObject};
use tokio::sync::oneshot;

use crate::civilization::{Civilization, Failure};

/// What a call came to: rule 3.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// Whether the call failed: the tool said so, or there is no
    /// answer.
    pub error: bool,
    /// What the tool answered, or why there is no answer.
    pub content: Vec<ContentBlock>,
}

impl Answer {
    /// No answer, and `why`.
    pub fn none(why: impl Into<String>) -> Answer {
        Answer { error: true, content: vec![ContentBlock::text(why)] }
    }
}

/// What the tool calls through: the civilization, or in a test, a fake.
#[derive(Default)]
pub struct Calls {
    /// The civilization, over the connection kept.
    civilization: Civilization,
    /// A fake, which a test plays the civilization's part through: asked in
    /// the civilization's place, where there is one.
    #[cfg(test)]
    fake: Option<std::sync::Arc<fake::Fake>>,
}

/// The agent, as a request names it.
fn named(agent: &key::Agent) -> reference::Agent {
    reference::Agent::TemplateIndex { template: agent.template.clone(), index: agent.index }
}

/// An answer of the civilization's, as it is said.
fn said(answer: &impl serde::Serialize) -> String {
    serde_json::to_string(answer).unwrap_or_default()
}

/// Why the agent was not connected to, and so whether to ask again: rule 8.
fn unconnected(error: connect::client::execute::ExecuteError) -> Failure {
    use connect::client::execute::ExecuteError as Error;
    let why = error.to_string();
    match error {
        Error::Unauthorized | Error::UnauthorizedWithMessage(_) | Error::NotFound | Error::Request(_) => Failure::Refused(why),
        Error::UnauthorizedWithError(error) | Error::Civilization(error) => Failure::Failed(format!("{why}: {}", said(&error))),
        _ => Failure::Lost(why),
    }
}

/// Whether the message was delivered, and if not, whether to ask again:
/// rule 8.
fn undelivered(answer: message::server::response::Frame) -> Result<(), Failure> {
    use message::server::response::Frame;
    match answer {
        Frame::Delivered => Ok(()),
        Frame::UnauthorizedWithError(_) | Frame::Error(_) => Err(Failure::Failed(said(&answer))),
        _ => Err(Failure::Refused(said(&answer))),
    }
}

/// Why Background connects as its agent: rule 7.
fn calling(job: u64, tool: &str) -> String {
    format!("Calling {tool} as the agent, for job {job} it made in Background")
}

/// Why Background messages its agent: rule 7.
fn telling(job: u64) -> String {
    format!("Telling the agent that a run of job {job} it made in Background has ended")
}

impl Calls {
    /// Call `tool` with `arguments`, as `agent`: rules 1 to 5. Nothing
    /// where `stop` was sent before the call ended.
    pub async fn call(&self, client: &Client, agent: &key::Agent, job: u64, tool: &str, arguments: JsonObject, mut stop: oneshot::Receiver<()>) -> Option<Answer> {
        #[cfg(test)]
        if let Some(fake) = &self.fake {
            return fake.call(tool, arguments, stop).await;
        }
        // Rule 1.
        let request = connect::client::request::Frame { agent: named(agent), justification: Some(calling(job, tool)), relay: None };
        let connected = self
            .civilization
            .ask(client, "the connection as the agent", |handle| {
                let request = request.clone();
                async move { connect::client::execute::execute(&handle, &request).await.map_err(unconnected) }
            })
            .await;
        let connected = match connected {
            Ok(connected) => connected,
            Err(why) => return Some(Answer::none(why)),
        };
        let answer = tokio::select! {
            // Rule 3.
            answered = connected.call_tool(CallToolRequestParams::new(tool.to_string()).with_arguments(arguments)) => Some(match answered {
                Ok(result) => {
                    let mut content = result.content;
                    // What a tool answers as structure alone is still read.
                    if let (true, Some(structured)) = (content.is_empty(), &result.structured_content) {
                        content.push(ContentBlock::text(structured.to_string()));
                    }
                    Answer { error: result.is_error == Some(true), content }
                }
                Err(error) => Answer::none(format!("the call was made, and no answer came back: {error}")),
            }),
            // Rule 4. A sender that is let go stops nothing.
            Ok(()) = &mut stop => None,
        };
        // Rule 2.
        let _ = connected.disconnect().await;
        answer
    }

    /// Tell `agent` the `text`, as a message to it: rule 6.
    pub async fn tell(&self, client: &Client, agent: &key::Agent, job: u64, text: String) -> Result<(), String> {
        #[cfg(test)]
        if let Some(fake) = &self.fake {
            fake.told.lock().await.push(text);
            return Ok(());
        }
        let request = message::client::request::Frame { agent: named(agent), message: message::client::request::Message::Chat { content: vec![ContentBlock::text(text)] }, watch: None, justification: Some(telling(job)), relay: None };
        self.civilization
            .ask(client, "the message", |handle| {
                let request = request.clone();
                async move { undelivered(message::client::execute::execute(&handle, &request).await.map_err(|error| Failure::Lost(error.to_string()))?) }
            })
            .await
    }
}

/// The civilization's part, played by a test.
#[cfg(test)]
pub mod fake {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use tokio::sync::{Mutex, Notify};

    use super::*;

    /// A civilization that answers every call `done`, unless the test says
    /// otherwise, and keeps what it was asked.
    #[derive(Default)]
    pub struct Fake {
        /// Every call made, in order: the tool, and what with.
        pub called: Mutex<Vec<(String, JsonObject)>>,
        /// What the next calls answer, in order, in place of `done`.
        pub answers: Mutex<VecDeque<Answer>>,
        /// Where there is one, a call does not end until it is
        /// notified, once for each call.
        pub gate: Mutex<Option<Arc<Notify>>>,
        /// How many calls were stopped.
        pub stopped: AtomicUsize,
        /// Everything the agent was told, in order.
        pub told: Mutex<Vec<String>>,
    }

    impl Fake {
        /// A call: rules 3 and 4.
        pub async fn call(&self, tool: &str, arguments: JsonObject, mut stop: oneshot::Receiver<()>) -> Option<Answer> {
            self.called.lock().await.push((tool.to_string(), arguments));
            let gate = self.gate.lock().await.clone();
            if let Some(gate) = gate {
                tokio::select! {
                    () = gate.notified() => {}
                    Ok(()) = &mut stop => {
                        self.stopped.fetch_add(1, Ordering::SeqCst);
                        return None;
                    }
                }
            }
            Some(self.answers.lock().await.pop_front().unwrap_or(Answer { error: false, content: vec![ContentBlock::text("done")] }))
        }
    }

    impl Calls {
        /// What calls through `fake`, and no civilization.
        pub fn of(fake: Arc<Fake>) -> Calls {
            Calls { civilization: Civilization::default(), fake: Some(fake) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_request_says_why_and_of_which_job() {
        assert_eq!(calling(3, "time_now"), "Calling time_now as the agent, for job 3 it made in Background");
        assert_eq!(telling(3), "Telling the agent that a run of job 3 it made in Background has ended");
    }

    #[test]
    fn a_clean_refusal_is_told_from_an_authorizer_with_no_answer() {
        use connect::client::execute::ExecuteError;
        use message::server::response::Frame;
        let error = || serde_json::from_value(serde_json::json!("the authorizer is down")).expect("an error");
        for refused in [unconnected(ExecuteError::Unauthorized), unconnected(ExecuteError::UnauthorizedWithMessage("not you".into())), unconnected(ExecuteError::NotFound)] {
            assert!(!refused.is_asked_again(), "{refused:?}");
        }
        for refused in [Frame::Unauthorized, Frame::UnauthorizedWithMessage("not you".into()), Frame::NoChat] {
            assert!(!undelivered(refused).expect_err("not delivered").is_asked_again());
        }
        for failed in [unconnected(ExecuteError::UnauthorizedWithError(error())), undelivered(Frame::UnauthorizedWithError(error())).expect_err("not delivered")] {
            assert!(matches!(&failed, Failure::Failed(why) if why.contains("is down")) && failed.is_asked_again(), "{failed:?}");
        }
        assert!(matches!(unconnected(ExecuteError::Closed), Failure::Lost(_)));
        assert_eq!(undelivered(Frame::Delivered), Ok(()));
    }
}
