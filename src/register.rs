//! `POST /register`: the registration, once, and what the tool asks of
//! the civilization.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use diverge_sdk::container_proxy::inside::register::request::Request;
use diverge_sdk::container_proxy::inside::register::response::Response;
use diverge_sdk::civilization::key;
use diverge_sdk::shared::containers::request::Which;
use diverge_sdk::shared::permission::{Grant, agents};
use serde_json::{Value, json};

use crate::arguments::Arguments;
use crate::state::Shared;

/// What the tool asks of the civilization, both over the agent that has it
/// and no other:
///
/// - **To connect as it**, which is how a job calls one of the agent's
///   own tools: the civilization serves the call as the agent, with the tools
///   the agent has, under the names the agent sees.
/// - **To send it a message**, which is how the agent is told a job has
///   finished.
fn permissions() -> Vec<Grant> {
    vec![Grant::Agents(agents::Permission::Over { actions: vec![agents::Over::Connect, agents::Over::Message], within: agents::Within::Attached })]
}

/// The agent a registration says this Background is of. A Background is
/// one agent's own, and nothing else, which is what its image's scope,
/// `instance`, makes every tool of it: a registration that names no
/// agent as its owner is not one the civilization makes of this image.
fn agent(request: &Request) -> Result<key::Agent, String> {
    match &request.which {
        Which::Owner(key::Owner::Agent(agent)) => Ok(agent.clone()),
        _ => Err("Background is one agent's own, and this registration names no agent as its owner".to_string()),
    }
}

/// `POST /register`. The rules:
///
/// 1. Arguments that are not [`Arguments`] are `400`, with why: this
///    is the only check of them there is, and what it says is what a
///    person reads as the tool's start error.
/// 2. A tool that is not one agent's own is `400`: see [`agent`].
/// 3. A second registration is `409`, whatever it carries.
/// 4. Otherwise `200`, with [`permissions`]. A tool declares no
///    tools. The jobs are run from then on: see
///    [`serve`](crate::jobs::serve).
pub async fn register(State(state): State<Shared>, Json(request): Json<Request>) -> Result<(StatusCode, Json<Response>), (StatusCode, Json<Value>)> {
    // Rule 1.
    serde_json::from_value::<Arguments>(request.arguments.clone()).map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({ "kind": "arguments", "error": error.to_string() }))))?;
    // Rule 2.
    let agent = agent(&request).map_err(|why| (StatusCode::BAD_REQUEST, Json(json!({ "kind": "owner", "error": why }))))?;
    // Rule 3.
    if state.agent.set(agent).is_err() {
        return Err((StatusCode::CONFLICT, Json(json!({ "kind": "registered", "error": "already registered, and it never changes" }))));
    }
    // Rule 4. The jobs run from now on, for the container's life.
    tokio::spawn(crate::jobs::serve(state.clone()));
    Ok((StatusCode::OK, Json(Response { dependencies: Vec::new(), permissions: permissions() })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tool_asks_to_connect_as_its_agent_and_to_tell_it() {
        assert_eq!(serde_json::to_value(permissions()).expect("the grants are JSON"), json!([{ "agents": { "actions": ["connect", "message"], "within": "attached" } }]));
    }

    fn registration(which: Value) -> Request {
        let mut request = json!({ "arguments": {}, "template": "77aa", "image": { "digest": "sha256:0000000000000000000000000000000000000000000000000000000000000000", "references": [] }, "kind": "tool" });
        request.as_object_mut().expect("an object").extend(which.as_object().expect("an object").clone());
        serde_json::from_value(request).expect("a registration")
    }

    #[test]
    fn a_background_is_one_agents_own() {
        let helper = json!({ "template": "9f2c", "index": 2, "name": "helper" });
        let agent = agent(&registration(json!({ "owner": { "agent": helper } }))).expect("an agent's");
        assert_eq!((agent.template.as_str(), agent.index, agent.name.as_deref()), ("9f2c", 2, Some("helper")));
        for other in [json!({ "owner": "template" }), json!({ "index": 0 })] {
            assert!(super::agent(&registration(other.clone())).expect_err("no agent's").contains("names no agent as its owner"), "{other}");
        }
    }
}
