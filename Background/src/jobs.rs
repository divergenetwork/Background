//! The jobs: each a call of one of the agent's own tools, made for it
//! in the background, once or on a schedule.
//!
//! The rules:
//!
//! 1. **A job is one tool and what it is called with.** Every run of
//!    it makes that call, as the agent: see [`calls`](crate::calls).
//! 2. **A job with no schedule runs once, now.**
//! 3. **A schedule says when to start, how often to repeat, or both.**
//!    With no `every_seconds` the job runs once, at `start`. With one
//!    it runs at `start`, or now where there is none, and again every
//!    that many seconds after, for `count` runs or without end.
//! 4. **A repeat keeps to its times.** A run is due at the start and
//!    at each whole number of periods after it, however long a run
//!    takes and however late one began.
//! 5. **One run of a job at a time.** A job that comes due while a run
//!    of it is in progress skips that time, and the skip is counted.
//! 6. **Times that passed while the tool was stopped are not made
//!    up.** A job that is overdue runs once, and is next due at its
//!    next time.
//! 7. **A run that ends leaves a result, and the agent is told**: with
//!    the job's `notification`, exactly as it was given, where it has
//!    one, and otherwise that the job has finished. See [`notice`].
//! 8. **A result is read once, the oldest first**, with when its call
//!    began and ended.
//! 9. **A job is gone when nothing is left of it**: it is not due
//!    again, no run of it is in progress, and its results are read.
//!    Or when it is deleted, which stops a call in progress and drops
//!    its results.
//! 10. **A run that the tool's stopping cut off is a failed run**: its
//!     result says so when the tool next starts.
//! 11. **At most [`MOST`] jobs.** One more is refused.

use std::io::Write as _;
use std::sync::PoisonError;
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use diverge_sdk::daemon::key;
use rmcp::model::{ContentBlock, JsonObject};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::calls::Answer;
use crate::page::{self, Asked};
use crate::state::Shared;
use crate::store::{self, Job, Kept, New};

/// How many jobs there may be: rule 11.
pub const MOST: i64 = 64;

/// The least `every_seconds` may be.
pub const LEAST: u64 = 60;

/// The most `every_seconds` may be: 366 days.
pub const LONGEST: u64 = 31_622_400;

/// How many characters a tool's name may be.
pub const TOOL: usize = 200;

/// How many characters a notification may be.
pub const NOTIFICATION: usize = 2000;

/// How many times keeping a result is tried.
const SETTLED: u32 = 3;

/// How long is waited before what failed is tried again.
const AGAIN: Duration = Duration::from_secs(5);

/// The longest the wait for the next job is, before looking again.
const LOOK: Duration = Duration::from_secs(600);

/// When a job runs: rule 3.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    /// When the first run is, as an RFC 3339 time with its offset:
    /// `2026-12-12T09:00:00Z`. Absent, now. A time that has passed is
    /// now.
    #[serde(default)]
    pub start: Option<String>,
    /// How many seconds are between one run and the next: 60 at least.
    /// Absent, the job runs once.
    #[serde(default)]
    pub every_seconds: Option<u64>,
}

/// What `create_job` takes.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Create {
    /// The tool to call: one of this agent's own, by the name this
    /// agent sees it by.
    pub tool: String,
    /// What to call it with. Absent, nothing: `{}`.
    #[serde(default)]
    pub arguments: Option<JsonObject>,
    /// When to run. Absent, once, now.
    #[serde(default)]
    pub schedule: Option<Schedule>,
    /// How many runs the schedule makes. Absent, a schedule that
    /// repeats does so until the job is deleted. Not allowed without
    /// `schedule`.
    #[serde(default)]
    pub count: Option<u64>,
    /// What this agent is told when a run ends, exactly as written
    /// here, in place of `Job N has finished`: 2000 characters at
    /// most.
    #[serde(default)]
    pub notification: Option<String>,
}

/// A time, as it is said.
pub fn said(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::AutoSi, true)
}

/// What an agent is told when a run of the job `id` ends: rule 7.
pub fn notice(id: u64, notification: Option<&str>) -> String {
    match notification {
        Some(notification) => format!("<Background>\n{notification}\n</Background>"),
        None => format!("<Background>\nJob {id} has finished\n</Background>"),
    }
}

/// When a job that repeats `every` seconds from `anchor` is next due
/// after `now`: rules 4 and 6.
pub fn next_due(anchor: DateTime<Utc>, every: u64, now: DateTime<Utc>) -> DateTime<Utc> {
    if now < anchor {
        return anchor;
    }
    let every = i64::try_from(every).unwrap_or(i64::MAX).max(1);
    let periods = (now - anchor).num_seconds().div_euclid(every).saturating_add(1);
    anchor + TimeDelta::try_seconds(periods.saturating_mul(every)).unwrap_or(TimeDelta::MAX)
}

/// The job that `asked` asks for, made at `now`: rules 1 to 3. What is
/// not a job is refused, with why.
pub fn planned(asked: Create, now: DateTime<Utc>) -> Result<New, String> {
    let Create { tool, arguments, schedule, count, notification } = asked;
    if tool.is_empty() || tool.chars().count() > TOOL {
        return Err(format!("`tool` is the name of one of this agent's tools, of 1 to {TOOL} characters"));
    }
    if let Some(notification) = &notification
        && (notification.is_empty() || notification.chars().count() > NOTIFICATION)
    {
        return Err(format!("`notification` is 1 to {NOTIFICATION} characters. Leave it out to be told `Job N has finished`"));
    }
    let (start, every_seconds, count) = match schedule {
        // Rule 2.
        None if count.is_some() => return Err("`count` is how many runs a schedule makes, and there is no `schedule`: a job without one runs once, now".to_string()),
        None => (None, None, None),
        // Rule 3.
        Some(Schedule { start: None, every_seconds: None }) => return Err("`schedule` says neither when to `start` nor `every_seconds`: give one, or both, or leave `schedule` out to run once, now".to_string()),
        Some(Schedule { start, every_seconds }) => {
            let start = start.map(|start| DateTime::parse_from_rfc3339(&start).map(|start| start.with_timezone(&Utc)).map_err(|error| format!("`schedule.start` is an RFC 3339 time with its offset, as `2026-12-12T09:00:00Z`, and `{start}` is not: {error}"))).transpose()?;
            match (every_seconds, count) {
                (_, Some(0)) => return Err("`count` is how many runs the schedule makes, and is at least 1".to_string()),
                (Some(every), _) if !(LEAST..=LONGEST).contains(&every) => return Err(format!("`schedule.every_seconds` is from {LEAST} to {LONGEST}, and {every} was given")),
                (None, Some(count)) if count > 1 => return Err(format!("`count` is {count}, and the schedule has no `every_seconds`, so nothing says when the runs after the first are: give `every_seconds`, or leave `count` out")),
                // A schedule that does not repeat makes one run, whatever it says.
                (None, _) => (start, None, None),
                (Some(every), count) => (start, Some(every), count),
            }
        }
    };
    Ok(New { tool, arguments: arguments.unwrap_or_default(), start, every_seconds, count, notification, created: now, next: start.unwrap_or(now) })
}

/// A job, as it is stated.
fn stated(job: &Job) -> Value {
    let mut said_of = Map::new();
    said_of.insert("id".to_string(), json!(job.id));
    said_of.insert("tool".to_string(), json!(job.tool));
    said_of.insert("arguments".to_string(), Value::Object(job.arguments.clone()));
    if job.start.is_some() || job.every_seconds.is_some() {
        let mut schedule = Map::new();
        if let Some(start) = job.start {
            schedule.insert("start".to_string(), json!(said(start)));
        }
        if let Some(every) = job.every_seconds {
            schedule.insert("every_seconds".to_string(), json!(every));
        }
        said_of.insert("schedule".to_string(), Value::Object(schedule));
    }
    if let Some(count) = job.count {
        said_of.insert("count".to_string(), json!(count));
    }
    if let Some(notification) = &job.notification {
        said_of.insert("notification".to_string(), json!(notification));
    }
    said_of.insert("created".to_string(), json!(said(job.created)));
    let state = match (job.started, job.next) {
        (Some(_), _) => "running",
        (None, Some(_)) => "scheduled",
        (None, None) => "finished",
    };
    said_of.insert("state".to_string(), json!(state));
    said_of.insert("runs".to_string(), json!(job.made));
    if let Some(count) = job.count {
        said_of.insert("runs_left".to_string(), json!(count.saturating_sub(job.made)));
    }
    if job.skipped > 0 {
        said_of.insert("skipped".to_string(), json!(job.skipped));
    }
    if let Some(started) = job.started {
        said_of.insert("started".to_string(), json!(said(started)));
    }
    if let Some(last) = job.last_started {
        said_of.insert("last_started".to_string(), json!(said(last)));
    }
    if let Some(next) = job.next {
        said_of.insert("next".to_string(), json!(said(next)));
    }
    said_of.insert("unread".to_string(), json!(job.unread));
    Value::Object(said_of)
}

/// What is said of an id that is no job's.
fn none(id: u64) -> String {
    format!("there is no job {id}: it was deleted, or it had no run left and its last result was read. `list_jobs` answers the jobs there are")
}

/// `create_job`: rules 1 to 3 and 11.
pub async fn create(state: &Shared, asked: Create, now: DateTime<Utc>) -> Result<Value, String> {
    let new = planned(asked, now)?;
    let instance = state.store.instance(&state.client).await?;
    let Some(id) = store::insert(instance, &new, MOST).await? else {
        return Err(format!("there are {MOST} jobs already, the most there may be: `delete_job` one, or `read_job` the results of those that have finished"));
    };
    state.wake.notify_one();
    Ok(match store::get(instance, id).await? {
        Some(job) => stated(&job),
        // It ran and was read, or was deleted, between two statements.
        None => json!({ "id": id }),
    })
}

/// `list_jobs`: every job, by id.
pub async fn list(state: &Shared, asked: Asked<'_>) -> Result<Value, String> {
    let instance = state.store.instance(&state.client).await?;
    let jobs = store::list(instance).await?;
    let (jobs, more_before, more_after) = page::cut(jobs, asked, |sorted, cursor| {
        let id: u64 = cursor.parse().map_err(|_| format!("`{cursor}` is no job's id"))?;
        Ok((sorted.partition_point(|job| job.id < id), sorted.partition_point(|job| job.id <= id)))
    })?;
    Ok(page::answered("jobs", jobs.iter().map(stated).collect(), more_before, more_after))
}

/// `read_job`: rules 8 and 9. What it answers is content: first what
/// is said of the result, then what the tool answered.
pub async fn read(state: &Shared, id: u64) -> Result<Vec<ContentBlock>, String> {
    let instance = state.store.instance(&state.client).await?;
    let Some(job) = store::get(instance, id).await? else { return Err(none(id)) };
    let Some(kept) = store::take(instance, id).await? else {
        return Err(match (job.started, job.next) {
            (Some(started), _) => format!("job {id} has no result to read: its call began at {} and has not ended. This agent is sent a message when it does", said(started)),
            (None, Some(next)) => format!("job {id} has no result to read: it next runs at {}", said(next)),
            (None, None) => format!("job {id} has no result to read"),
        });
    };
    // Rule 9.
    let ended = store::spent(instance, id).await?;
    let of = json!({ "id": id, "run": kept.run, "tool": job.tool, "started": said(kept.started), "finished": said(kept.finished), "error": kept.error, "unread": job.unread.saturating_sub(1), "ended": ended });
    let mut content = vec![ContentBlock::text(of.to_string())];
    content.extend(kept.content);
    Ok(content)
}

/// `delete_job`: rule 9.
pub async fn delete(state: &Shared, id: u64) -> Result<Value, String> {
    let instance = state.store.instance(&state.client).await?;
    let removed = store::remove(instance, id).await?;
    let stop = state.running.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
    let stopped = stop.is_some_and(|stop| stop.send(()).is_ok());
    if !removed {
        return Err(none(id));
    }
    state.wake.notify_one();
    Ok(json!({ "id": id, "deleted": true, "stopped": stopped }))
}

/// What cannot be said to anyone is written where a container's log
/// is read.
fn log(why: &str) {
    let _ = writeln!(std::io::stderr(), "{why}");
}

/// A run ended, with `kept`: rule 7. A result that cannot be kept is
/// tried again, and then lost.
async fn settle(state: &Shared, agent: &key::Agent, job: &Job, kept: Kept) {
    let mut attempt = 1;
    let there = loop {
        let done = match state.store.instance(&state.client).await {
            Ok(instance) => store::finish(instance, job.id, &kept).await,
            Err(why) => Err(why),
        };
        match done {
            Ok(there) => break there,
            Err(why) if attempt == SETTLED => return log(&format!("the result of run {} of job {} is lost: {why}", kept.run, job.id)),
            Err(_) => {
                attempt += 1;
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    };
    // A job that was deleted meanwhile has no result, and tells nobody.
    if there && let Err(why) = state.calls.tell(&state.client, agent, notice(job.id, job.notification.as_deref())).await {
        log(&format!("the agent could not be told of job {}: {why}", job.id));
    }
}

/// One run of `job`, begun at `started`: rules 1 and 7.
async fn run(state: Shared, agent: key::Agent, job: Job, run: u64, started: DateTime<Utc>, stop: oneshot::Receiver<()>) {
    let answer = state.calls.call(&state.client, &agent, &job.tool, job.arguments.clone(), stop).await;
    // Rule 9: a call that was stopped is a deleted job's.
    let Some(answer) = answer else { return };
    state.running.lock().unwrap_or_else(PoisonError::into_inner).remove(&job.id);
    settle(&state, &agent, &job, Kept { run, started, finished: Utc::now(), error: answer.error, content: answer.content }).await;
}

/// Begin a run of every job that is due at `now`: rules 4 to 6.
/// Answers the runs begun, each of which ends when its call does.
pub async fn tick(state: &Shared, now: DateTime<Utc>) -> Result<Vec<JoinHandle<()>>, String> {
    let agent = state.agent()?.clone();
    let instance = state.store.instance(&state.client).await?;
    let mut begun = Vec::new();
    for job in store::due(instance, now).await? {
        // Rules 4 and 6.
        let again = job.every_seconds.map(|every| next_due(job.start.unwrap_or(job.created), every, now));
        // Rule 5.
        if job.started.is_some() {
            store::skip(instance, job.id, again).await?;
            continue;
        }
        let number = job.made + 1;
        let next = match job.count {
            Some(count) if number >= count => None,
            _ => again,
        };
        store::begin(instance, job.id, now, next).await?;
        // What stops the call is kept before the call is made, so a
        // job deleted at once is stopped all the same.
        let (stop, stopped) = oneshot::channel();
        state.running.lock().unwrap_or_else(PoisonError::into_inner).insert(job.id, stop);
        begun.push(tokio::spawn(run(state.clone(), agent.clone(), job, number, now, stopped)));
    }
    Ok(begun)
}

/// Say of every run the tool's stopping cut off that it failed: rule
/// 10.
pub async fn recover(state: &Shared, now: DateTime<Utc>) -> Result<(), String> {
    let agent = state.agent()?.clone();
    let instance = state.store.instance(&state.client).await?;
    for job in store::interrupted(instance).await? {
        let kept = Kept { run: job.made, started: job.started.unwrap_or(now), finished: now, error: true, content: Answer::none("Background stopped while this call was in progress, so how the call ended is not known").content };
        settle(state, &agent, &job, kept).await;
    }
    Ok(())
}

/// The jobs, run as they come due, for the container's life. It is
/// begun once, when the tool is registered.
pub async fn serve(state: Shared) {
    // Rule 10, before anything runs.
    while let Err(why) = recover(&state, Utc::now()).await {
        log(&why);
        tokio::time::sleep(AGAIN).await;
    }
    loop {
        let now = Utc::now();
        let next = async {
            tick(&state, now).await?;
            store::earliest(state.store.instance(&state.client).await?).await
        };
        let wait = match next.await {
            // What is due is looked for again soon after it is due,
            // and in any case before long.
            Ok(Some(next)) => (next - now).to_std().unwrap_or_default().clamp(Duration::from_millis(50), LOOK),
            Ok(None) => LOOK,
            Err(why) => {
                log(&why);
                AGAIN
            }
        };
        tokio::select! {
            () = state.wake.notified() => {}
            () = tokio::time::sleep(wait) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use tokio::sync::Notify;

    use super::*;
    use crate::calls::fake::Fake;
    use crate::state::faked;

    /// A whole second, `seconds` after a fixed one.
    fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + seconds, 0).expect("a time")
    }

    fn asked(value: Value) -> Create {
        serde_json::from_value(value).expect("what `create_job` takes")
    }

    /// Begin what is due at `now`, and wait for every run begun to
    /// end. Answers how many were begun.
    async fn ran(state: &Shared, now: DateTime<Utc>) -> usize {
        let begun = tick(state, now).await.expect("a tick");
        let count = begun.len();
        for run in begun {
            run.await.expect("a run");
        }
        count
    }

    /// What `read_job` says of a result, and what the tool answered.
    async fn result(state: &Shared, id: u64) -> (Value, Vec<String>) {
        let content = read(state, id).await.expect("a result");
        let texts: Vec<String> = content.iter().map(|block| block.as_text().expect("text").text.clone()).collect();
        (serde_json::from_str(&texts[0]).expect("what is said of it"), texts[1..].to_vec())
    }

    fn told(fake: &Fake) -> Vec<String> {
        fake.told.lock().expect("the fake").clone()
    }

    fn block_on(test: impl Future<Output = ()>) {
        tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("a runtime").block_on(test);
    }

    #[test]
    fn the_agent_is_told_the_notification_as_it_was_given_or_that_the_job_finished() {
        assert_eq!(notice(7, None), "<Background>\nJob 7 has finished\n</Background>");
        assert_eq!(notice(7, Some("  Check the queue.\nThen reply. ")), "<Background>\n  Check the queue.\nThen reply. \n</Background>");
    }

    #[test]
    fn a_repeat_keeps_to_its_times() {
        // Before its start, at it, between two times, and on one.
        assert_eq!(next_due(at(100), 60, at(0)), at(100));
        assert_eq!(next_due(at(0), 60, at(0)), at(60));
        assert_eq!(next_due(at(0), 60, at(59)), at(60));
        assert_eq!(next_due(at(0), 60, at(60)), at(120));
        // Rule 6: what passed is not made up.
        assert_eq!(next_due(at(0), 3600, at(9000)), at(10800));
    }

    #[test]
    fn a_job_is_planned_from_what_is_asked() {
        // Rule 2.
        let once = planned(asked(json!({ "tool": "x_run_psyop", "arguments": { "name": "eth" } })), at(0)).expect("a job");
        assert_eq!((once.tool.as_str(), once.arguments.get("name"), once.start, once.every_seconds, once.count, once.next, once.created), ("x_run_psyop", Some(&json!("eth")), None, None, None, at(0), at(0)));
        assert!(planned(asked(json!({ "tool": "t", "count": 2 })), at(0)).expect_err("no schedule").contains("there is no `schedule`"));
        // Rule 3.
        let later = planned(asked(json!({ "tool": "t", "schedule": { "start": "2027-01-15T08:01:40+00:00" }, "count": 1 })), at(0)).expect("a job");
        assert_eq!((later.start, later.every_seconds, later.count, later.next), (Some(at(100)), None, None, at(100)));
        let repeat = planned(asked(json!({ "tool": "t", "schedule": { "every_seconds": 3600 }, "count": 5, "notification": "Look." })), at(0)).expect("a job");
        assert_eq!((repeat.start, repeat.every_seconds, repeat.count, repeat.next, repeat.notification.as_deref()), (None, Some(3600), Some(5), at(0), Some("Look.")));
        assert_eq!(planned(asked(json!({ "tool": "t", "schedule": { "every_seconds": 60 } })), at(0)).expect("a job").count, None);
        // What is no job.
        for (what, why) in [
            (json!({ "tool": "" }), "1 to 200 characters"),
            (json!({ "tool": "t", "notification": "" }), "1 to 2000 characters"),
            (json!({ "tool": "t", "schedule": {} }), "neither when to `start` nor `every_seconds`"),
            (json!({ "tool": "t", "schedule": { "start": "tomorrow" } }), "`tomorrow` is not"),
            (json!({ "tool": "t", "schedule": { "every_seconds": 59 } }), "from 60 to"),
            (json!({ "tool": "t", "schedule": { "every_seconds": 60 }, "count": 0 }), "at least 1"),
            (json!({ "tool": "t", "schedule": { "start": "2027-01-15T08:01:40Z" }, "count": 2 }), "no `every_seconds`"),
        ] {
            assert!(planned(asked(what.clone()), at(0)).expect_err("refused").contains(why), "{what}");
        }
        assert!(serde_json::from_value::<Create>(json!({ "tool": "t", "every_seconds": 60 })).is_err());
    }

    #[test]
    fn a_job_with_no_schedule_runs_once_now_and_is_gone_when_read() {
        block_on(async {
            let fake = Arc::new(Fake::default());
            let Some(state) = faked(&fake, "once").await else { return };
            let made = create(&state, asked(json!({ "tool": "x_run_psyop", "arguments": { "name": "eth" } })), at(0)).await.expect("made");
            assert_eq!((made["id"].clone(), made["state"].clone(), made["next"].clone(), made["unread"].clone()), (json!(0), json!("scheduled"), json!("2027-01-15T08:00:00Z"), json!(0)));
            assert!(read(&state, 0).await.expect_err("not run").contains("it next runs at"));
            assert_eq!(ran(&state, at(0)).await, 1);
            assert_eq!(*fake.called.lock().expect("the fake"), [("x_run_psyop".to_string(), json!({ "name": "eth" }).as_object().expect("an object").clone())]);
            // Rule 7.
            assert_eq!(told(&fake), ["<Background>\nJob 0 has finished\n</Background>"]);
            let listed = list(&state, Asked::default()).await.expect("listed");
            assert_eq!((listed["jobs"][0]["state"].clone(), listed["jobs"][0]["runs"].clone(), listed["jobs"][0]["unread"].clone(), listed["jobs"][0].get("next")), (json!("finished"), json!(1), json!(1), None));
            // It is not due again.
            assert_eq!(ran(&state, at(1000)).await, 0);
            // Rules 8 and 9.
            let (of, answered) = result(&state, 0).await;
            assert_eq!((of["id"].clone(), of["run"].clone(), of["tool"].clone(), of["started"].clone(), of["error"].clone(), of["unread"].clone(), of["ended"].clone()), (json!(0), json!(1), json!("x_run_psyop"), json!("2027-01-15T08:00:00Z"), json!(false), json!(0), json!(true)));
            assert!(DateTime::parse_from_rfc3339(of["finished"].as_str().expect("a time")).is_ok());
            assert_eq!(answered, ["done"]);
            assert!(read(&state, 0).await.expect_err("gone").contains("there is no job 0"));
            assert_eq!(list(&state, Asked::default()).await.expect("listed")["jobs"], json!([]));
        });
    }

    #[test]
    fn a_schedule_starts_later_repeats_and_ends_after_its_count() {
        block_on(async {
            let fake = Arc::new(Fake::default());
            let Some(state) = faked(&fake, "repeat").await else { return };
            fake.answers.lock().expect("the fake").extend([Answer { error: false, content: vec![ContentBlock::text("first")] }, Answer::none("second failed")]);
            create(&state, asked(json!({ "tool": "t", "schedule": { "start": "2027-01-15T08:01:40Z", "every_seconds": 60 }, "count": 2, "notification": "Psyop eth ran.\nCheck the queue." })), at(0)).await.expect("made");
            // Rule 3: not before its start.
            assert_eq!(ran(&state, at(99)).await, 0);
            assert_eq!(ran(&state, at(100)).await, 1);
            let job = &list(&state, Asked::default()).await.expect("listed")["jobs"][0];
            assert_eq!((job["state"].clone(), job["runs"].clone(), job["runs_left"].clone(), job["next"].clone(), job["schedule"].clone()), (json!("scheduled"), json!(1), json!(1), json!("2027-01-15T08:02:40Z"), json!({ "start": "2027-01-15T08:01:40Z", "every_seconds": 60 })));
            // Rule 4: not between two times.
            assert_eq!(ran(&state, at(130)).await, 0);
            assert_eq!(ran(&state, at(161)).await, 1);
            // After its count, never.
            assert_eq!(ran(&state, at(100_000)).await, 0);
            // Rule 7: the notification, as it was given.
            assert_eq!(told(&fake), ["<Background>\nPsyop eth ran.\nCheck the queue.\n</Background>"; 2]);
            // Rule 8: the oldest first.
            let (of, answered) = result(&state, 0).await;
            assert_eq!((of["run"].clone(), of["started"].clone(), of["error"].clone(), of["unread"].clone(), of["ended"].clone(), answered), (json!(1), json!("2027-01-15T08:01:40Z"), json!(false), json!(1), json!(false), vec!["first".to_string()]));
            let (of, answered) = result(&state, 0).await;
            assert_eq!((of["run"].clone(), of["started"].clone(), of["error"].clone(), of["unread"].clone(), of["ended"].clone(), answered), (json!(2), json!("2027-01-15T08:02:41Z"), json!(true), json!(0), json!(true), vec!["second failed".to_string()]));
        });
    }

    #[test]
    fn a_job_that_is_overdue_runs_once_and_keeps_to_its_times() {
        block_on(async {
            let fake = Arc::new(Fake::default());
            let Some(state) = faked(&fake, "overdue").await else { return };
            create(&state, asked(json!({ "tool": "t", "schedule": { "every_seconds": 3600 } })), at(0)).await.expect("made");
            // Rule 6: two and a half periods late.
            assert_eq!(ran(&state, at(9000)).await, 1);
            assert_eq!(ran(&state, at(9001)).await, 0);
            assert_eq!(list(&state, Asked::default()).await.expect("listed")["jobs"][0]["next"], json!(said(at(10800))));
            // Without a count it has no end, and says no runs left.
            assert_eq!(list(&state, Asked::default()).await.expect("listed")["jobs"][0].get("runs_left"), None);
        });
    }

    #[test]
    fn a_job_that_comes_due_while_it_runs_skips_that_time() {
        block_on(async {
            let fake = Arc::new(Fake::default());
            let Some(state) = faked(&fake, "skip").await else { return };
            let gate = Arc::new(Notify::new());
            *fake.gate.lock().expect("the fake") = Some(gate.clone());
            create(&state, asked(json!({ "tool": "slow", "schedule": { "every_seconds": 60 } })), at(0)).await.expect("made");
            let begun = tick(&state, at(0)).await.expect("a tick");
            assert_eq!(begun.len(), 1);
            assert!(read(&state, 0).await.expect_err("running").contains("has not ended"));
            // Rule 5.
            assert_eq!(tick(&state, at(60)).await.expect("a tick").len(), 0);
            let job = &list(&state, Asked::default()).await.expect("listed")["jobs"][0];
            assert_eq!((job["state"].clone(), job["runs"].clone(), job["skipped"].clone(), job["started"].clone(), job["next"].clone()), (json!("running"), json!(1), json!(1), json!(said(at(0))), json!(said(at(120)))));
            gate.notify_one();
            for run in begun {
                run.await.expect("a run");
            }
            gate.notify_one();
            assert_eq!(ran(&state, at(120)).await, 1);
            assert_eq!(list(&state, Asked::default()).await.expect("listed")["jobs"][0]["unread"], json!(2));
        });
    }

    #[test]
    fn a_job_that_is_deleted_is_stopped_and_leaves_nothing() {
        block_on(async {
            let fake = Arc::new(Fake::default());
            let Some(state) = faked(&fake, "delete").await else { return };
            *fake.gate.lock().expect("the fake") = Some(Arc::new(Notify::new()));
            create(&state, asked(json!({ "tool": "slow" })), at(0)).await.expect("made");
            create(&state, asked(json!({ "tool": "later", "schedule": { "start": "2027-01-15T09:00:00Z" } })), at(0)).await.expect("made");
            let begun = tick(&state, at(0)).await.expect("a tick");
            // Rule 9.
            assert_eq!(delete(&state, 0).await, Ok(json!({ "id": 0, "deleted": true, "stopped": true })));
            for run in begun {
                run.await.expect("a run");
            }
            assert_eq!((fake.stopped.load(Ordering::SeqCst), told(&fake).len()), (1, 0));
            assert_eq!(delete(&state, 1).await, Ok(json!({ "id": 1, "deleted": true, "stopped": false })));
            assert!(delete(&state, 1).await.expect_err("gone").contains("there is no job 1"));
            assert_eq!(list(&state, Asked::default()).await.expect("listed")["jobs"], json!([]));
            // An id is not used again.
            assert_eq!(create(&state, asked(json!({ "tool": "t" })), at(0)).await.expect("made")["id"], json!(2));
        });
    }

    #[test]
    fn a_run_the_tools_stopping_cut_off_is_a_failed_run() {
        block_on(async {
            let fake = Arc::new(Fake::default());
            let Some(state) = faked(&fake, "recover").await else { return };
            create(&state, asked(json!({ "tool": "t" })), at(0)).await.expect("made");
            // A run begun, and never ended: the tool stopped.
            let instance = state.store.instance(&state.client).await.expect("the database");
            store::begin(instance, 0, at(0), None).await.expect("begun");
            // Rule 10.
            recover(&state, at(500)).await.expect("recovered");
            assert_eq!(told(&fake), ["<Background>\nJob 0 has finished\n</Background>"]);
            let (of, answered) = result(&state, 0).await;
            assert_eq!((of["run"].clone(), of["started"].clone(), of["finished"].clone(), of["error"].clone(), of["ended"].clone()), (json!(1), json!(said(at(0))), json!(said(at(500))), json!(true), json!(true)));
            assert!(answered[0].contains("Background stopped while this call was in progress"));
            // Nothing is cut off twice.
            recover(&state, at(600)).await.expect("recovered");
            assert_eq!(told(&fake).len(), 1);
        });
    }

    #[test]
    fn there_are_sixty_four_jobs_at_most_and_a_list_is_paged() {
        block_on(async {
            let fake = Arc::new(Fake::default());
            let Some(state) = faked(&fake, "most").await else { return };
            for _ in 0..64 {
                create(&state, asked(json!({ "tool": "t", "schedule": { "start": "2027-01-15T09:00:00Z" } })), at(0)).await.expect("made");
            }
            // Rule 11.
            assert!(create(&state, asked(json!({ "tool": "t" })), at(0)).await.expect_err("too many").contains("64 jobs already"));
            let ids = |page: &Value| page["jobs"].as_array().expect("jobs").iter().map(|job| job["id"].as_u64().expect("an id")).collect::<Vec<_>>();
            let first = list(&state, Asked::default()).await.expect("listed");
            assert_eq!((ids(&first).len(), first["more_before"].clone(), first["more_after"].clone()), (50, json!(false), json!(true)));
            let next = list(&state, Asked { after: Some("49"), before: None, count: Some(3) }).await.expect("listed");
            assert_eq!((ids(&next), next["more_before"].clone(), next["more_after"].clone()), (vec![50, 51, 52], json!(true), json!(true)));
            assert_eq!(ids(&list(&state, Asked { after: None, before: Some("2"), count: None }).await.expect("listed")), [0, 1]);
            assert!(list(&state, Asked { after: Some("x"), before: None, count: None }).await.expect_err("no id").contains("no job's id"));
        });
    }
}
