//! The MCP server at `/mcp`: the tools an agent calls.
//!
//! To add a tool: a parameters type, an entry in [`NAMES`] and in
//! [`all`], and an arm in [`call`].

use std::sync::Arc;

use chrono::Utc;
use rmcp::model::{CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation, JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler};
use schemars::JsonSchema;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::NAME;
use crate::jobs::{self, Create};
use crate::page::Asked;
use crate::state::Shared;

/// Every tool's name, in the order they are listed.
pub const NAMES: [&str; 5] = ["create_job", "list_jobs", "read_job", "delete_job", "get_time"];

/// What `get_time` takes: nothing.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Nothing {}

/// What `list_jobs` takes.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListJobs {
    /// List only the jobs after this one, by its id. The last `id` of
    /// one answer, to have the next page.
    #[serde(default)]
    pub after: Option<u64>,
    /// List only the jobs before this one, by its id. Alone, it asks
    /// for the page that ends just before it.
    #[serde(default)]
    pub before: Option<u64>,
    /// How many to answer at most. Absent, 50.
    #[serde(default)]
    pub count: Option<u64>,
}

/// What `read_job` and `delete_job` take.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Id {
    /// The job's `id`, as `create_job` answered it and `list_jobs`
    /// states it.
    pub id: u64,
}

/// Every tool, as `tools/list` states them.
///
/// A description is what an agent reads to decide whether to call the
/// tool and how: say what it does, what it answers and what it keeps.
pub fn all() -> Vec<Tool> {
    vec![
        tool::<Create>(
            "create_job",
            "Have one of this agent's own tools called in the background: `tool`, by the name this agent calls it by, with `arguments`. The call is made for this agent, as this agent, and this call answers at once, with the job and its `id`, without waiting for it. \
             With no `cron` the job runs once, now. `cron` is a cron expression of five fields, minute, hour, day of the month, month and day of the week, in UTC: `0 9 * * *` is every day at 09:00 UTC, `*/15 * * * *` every quarter of an hour. The job runs at each time it names, the first being the next one from now. \
             `count` is how many runs the schedule makes, and is refused without `cron`: with `count` 1 a job runs once, at the next time `cron` names. Without `count` it runs until `delete_job`. \
             When a run ends, this agent is sent a message, `Job N has finished` between `<Background>` and `</Background>`, and `read_job` reads what the tool answered. `notification`, where given, is what that message says in its place, exactly as written. \
             One run of a job at a time: a time that comes while a run is still going is skipped. At most 64 jobs.",
        ),
        tool::<ListJobs>(
            "list_jobs",
            "This agent's jobs, as `jobs`, by id: each with its `id`, its `tool` and `arguments`, its `cron`, `count` and `notification` where it has them, when it was `created`, its `state`, how many `runs` it has begun, `runs_left` where it has a `count`, how many times were `skipped`, when the run in progress `started`, when the last run began as `last_started`, when it is `next` due, and how many results are `unread`. \
             `state` is `running` while a call is in progress, `scheduled` while it is due again, and `finished` where only its results are left to read. \
             `count` is how many to answer at most, 50 where absent. `more_after` says there are more: ask again with `after` the last `id` answered. `before` asks for the page that ends just before an id, and `more_before` says there are jobs before the page.",
        ),
        tool::<Id>(
            "read_job",
            "Read the oldest result of a job that is not read yet, by the job's `id`. Answers content: first a text block of JSON with the job's `id`, which `run` of it this is, the `tool`, when the call `started` and when it `finished`, whether it was an `error`, how many more results of the job are `unread`, and `ended`, whether the job is gone now; then what the tool answered, as it answered it. \
             A result is read once. A job keeps its 10 newest unread results, and an older one is dropped. A job with no run left is gone once its last result is read. A job with no result yet is an error that says whether it runs now or when it runs next.",
        ),
        tool::<Id>("delete_job", "Delete a job, by its `id`: a call of it in progress is stopped, it runs no more, and its unread results are dropped. Answers the `id`, `deleted`, and `stopped`, whether a call was in progress. An id that is no job's is an error."),
        tool::<Nothing>(
            "get_time",
            "The time now, to write a `cron` by. It takes nothing. Answers `utc`, the time in UTC, which is what a `cron` is read in; `local`, the same moment on the machine the civilization runs on, with its offset from UTC; and `timezone`, that machine's zone, by name. \
             A local time is made a UTC one by taking the offset away: where `local` ends `-06:00`, 09:00 local is 15:00 UTC, which `0 15 * * *` names. Where the zone has summer time the offset changes with it, and a `cron` does not follow: it keeps its UTC times. The zone is the civilization's machine's, which may not be where this agent's people are.",
        ),
    ]
}

/// What a tool answers: a value, or content as it is.
enum Answered {
    /// A value, answered as structure.
    Value(Value),
    /// Content, answered as it is.
    Content(Vec<ContentBlock>),
}

/// Do what the tool `name` does with `arguments`.
async fn answer(state: &Shared, name: &str, arguments: JsonObject) -> Result<Answered, String> {
    match name {
        "create_job" => jobs::create(state, parameters(arguments)?, Utc::now()).await.map(Answered::Value),
        "list_jobs" => {
            let ListJobs { after, before, count } = parameters(arguments)?;
            let (after, before) = (after.map(|id| id.to_string()), before.map(|id| id.to_string()));
            jobs::list(state, Asked { after: after.as_deref(), before: before.as_deref(), count }).await.map(Answered::Value)
        }
        "read_job" => jobs::read(state, parameters::<Id>(arguments)?.id).await.map(Answered::Content),
        "delete_job" => jobs::delete(state, parameters::<Id>(arguments)?.id).await.map(Answered::Value),
        "get_time" => {
            let Nothing {} = parameters(arguments)?;
            jobs::time(state, Utc::now()).await.map(Answered::Value)
        }
        _ => Err(format!("there is no tool named {name}")),
    }
}

/// Call the tool `name` with `arguments`. A tool's own failure is its
/// error result, for the agent to read.
async fn call(state: &Shared, name: &str, arguments: JsonObject) -> CallToolResult {
    match answer(state, name, arguments).await {
        Ok(Answered::Value(value)) => CallToolResult::structured(value),
        Ok(Answered::Content(content)) => CallToolResult::success(content),
        Err(why) => CallToolResult::error(vec![ContentBlock::text(why)]),
    }
}

/// A tool, its input schema the JSON Schema of its parameters.
fn tool<P: JsonSchema>(name: &'static str, description: &'static str) -> Tool {
    let schema = serde_json::to_value(schemars::schema_for!(P)).ok().and_then(|value| value.as_object().cloned()).unwrap_or_default();
    Tool::new(name, description, Arc::new(schema))
}

/// The call's arguments, read as the tool's parameters.
fn parameters<P: DeserializeOwned>(arguments: JsonObject) -> Result<P, String> {
    serde_json::from_value(Value::Object(arguments)).map_err(|error| format!("the parameters are not what this tool takes: {error}"))
}

/// The MCP server: one for each session the proxy opens, all sharing
/// the container's state.
#[derive(Clone)]
pub struct Server(pub Shared);

impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(Implementation::new(NAME, env!("CARGO_PKG_VERSION")))
    }

    async fn list_tools(&self, _request: Option<PaginatedRequestParams>, _context: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(all()))
    }

    async fn call_tool(&self, request: CallToolRequestParams, _context: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        if !NAMES.contains(&request.name.as_ref()) {
            return Err(ErrorData::invalid_params(format!("there is no tool named {}", request.name), None));
        }
        Ok(CallToolResponse::from(call(&self.0, &request.name, request.arguments.clone().unwrap_or_default()).await))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::calls::fake::Fake;
    use crate::state::faked;

    #[test]
    fn every_name_is_a_tool_and_no_description_breaks_a_line() {
        let all = all();
        assert_eq!(all.iter().map(|tool| tool.name.as_ref()).collect::<Vec<_>>(), NAMES);
        for tool in &all {
            let description = tool.description.as_deref().unwrap_or_default();
            assert!(!description.is_empty() && !description.contains('\n') && !description.contains("  "), "{}", tool.name);
        }
    }

    /// The arguments of a call, from JSON.
    fn with(value: Value) -> JsonObject {
        value.as_object().expect("an object").clone()
    }

    /// A result, as the agent is sent it.
    fn sent(result: &CallToolResult) -> Value {
        serde_json::to_value(result).expect("a result is JSON")
    }

    #[test]
    fn a_job_is_made_listed_read_and_deleted_through_the_tools() {
        tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("a runtime").block_on(async {
            let fake = Arc::new(Fake::default());
            let Some(state) = faked(&fake, "mcp").await else { return };
            // What is not what a tool takes is its error, and makes nothing.
            let refused = sent(&call(&state, "create_job", with(json!({ "tool": "t", "count": 3 }))).await);
            assert_eq!(refused["isError"], json!(true));
            assert!(refused["content"][0]["text"].as_str().expect("why").contains("there is no `cron`"));
            assert_eq!(sent(&call(&state, "create_job", with(json!({ "tool": "t", "when": "now" }))).await)["isError"], json!(true));
            // Made, with a time far off, and listed.
            let made = sent(&call(&state, "create_job", with(json!({ "tool": "x_run_psyop", "arguments": { "name": "eth" }, "cron": "0 0 1 1 *", "count": 3, "notification": "Look." }))).await);
            let next = made["structuredContent"]["next"].as_str().expect("a time").to_string();
            assert!(next.ends_with("-01-01T00:00:00Z"), "{next}");
            assert_eq!((made.get("isError"), made["structuredContent"]["id"].clone(), made["structuredContent"]["state"].clone()), (Some(&json!(false)), json!(0), json!("scheduled")));
            let listed = sent(&call(&state, "list_jobs", JsonObject::new()).await);
            assert_eq!(
                listed["structuredContent"]["jobs"][0],
                json!({ "id": 0, "tool": "x_run_psyop", "arguments": { "name": "eth" }, "cron": "0 0 1 1 *", "count": 3, "notification": "Look.",
                    "created": made["structuredContent"]["created"], "state": "scheduled", "runs": 0, "runs_left": 3, "next": next, "unread": 0 })
            );
            assert_eq!(sent(&call(&state, "list_jobs", with(json!({ "after": 0 }))).await)["structuredContent"], json!({ "jobs": [], "more_before": true, "more_after": false }));
            // Nothing to read yet, and then deleted.
            let unread = sent(&call(&state, "read_job", with(json!({ "id": 0 }))).await);
            assert!(unread["content"][0]["text"].as_str().expect("why").contains(&format!("it next runs at {next}")));
            assert_eq!(sent(&call(&state, "delete_job", with(json!({ "id": 0 }))).await)["structuredContent"], json!({ "id": 0, "deleted": true, "stopped": false }));
            assert_eq!(sent(&call(&state, "delete_job", with(json!({ "id": 0 }))).await)["isError"], json!(true));
            // A result is answered as content: what is said of it, then what the tool answered.
            call(&state, "create_job", with(json!({ "tool": "t" }))).await;
            for run in jobs::tick(&state, Utc::now()).await.expect("a tick") {
                run.await.expect("a run");
            }
            let read = sent(&call(&state, "read_job", with(json!({ "id": 1 }))).await);
            let of: Value = serde_json::from_str(read["content"][0]["text"].as_str().expect("text")).expect("JSON");
            assert_eq!((read.get("isError"), of["id"].clone(), of["run"].clone(), of["error"].clone(), of["ended"].clone(), read["content"][1]["text"].clone()), (Some(&json!(false)), json!(1), json!(1), json!(false), json!(true), json!("done")));
        });
    }
}
