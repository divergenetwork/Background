//! What is kept, in the tool's database: the jobs, and the results
//! that are not read yet.
//!
//! The proxy beside the program serves it Postgres on the loopback, in
//! three scopes. One is used here: **`Instance`**, this Background's
//! alone, which goes with the agent it is of.
//!
//! The rules:
//!
//! 1. **A job has an id**, which counts up from 0 and is never used
//!    again, whatever is deleted and however often the tool starts.
//! 2. **A job says when it is next due**, or that it is not due again.
//! 3. **A job says when the run in progress began**, or that none is.
//!    One that says so when the tool starts was cut off.
//! 4. **A run that ends leaves a result**, kept until it is read. Of
//!    one job, the [`KEPT`] newest are kept, and an older one is
//!    dropped.
//! 5. **A result is read once**, the oldest first.
//! 6. **A job that is deleted takes its results with it**, and a run
//!    of it that ends afterwards leaves none.

use chrono::{DateTime, NaiveDateTime, Utc};
use diverge_sdk::container_proxy::inside::{Client, Scope};
use rmcp::model::{ContentBlock, JsonObject};
use sqlx::postgres::{PgPoolOptions, PgRow};
use sqlx::types::Json;
use sqlx::{PgPool, Row as _};
use tokio::sync::OnceCell;

/// How many times making the tables is tried.
const ENSURED: u32 = 3;

/// How many unread results of one job are kept: rule 4.
pub const KEPT: i64 = 10;

/// What the database holds: rule 1's ids, the jobs, and the results.
const TABLES: [&str; 3] = [
    "create sequence if not exists job_ids minvalue 0 start with 0",
    "create table if not exists jobs (id bigint primary key, tool text not null, arguments jsonb not null, cron text, runs bigint, notification text, created timestamptz not null, \
     made bigint not null default 0, skipped bigint not null default 0, next_at timestamptz, started timestamptz, last_started timestamptz)",
    "create table if not exists results (job bigint not null, run bigint not null, started timestamptz not null, finished timestamptz not null, error boolean not null, content jsonb not null, primary key (job, run))",
];

/// A job to be kept.
#[derive(Debug, Clone, PartialEq)]
pub struct New {
    /// The tool it calls, by the name its agent sees.
    pub tool: String,
    /// What the tool is called with.
    pub arguments: JsonObject,
    /// When it runs, as a cron expression, where it has a schedule.
    pub cron: Option<String>,
    /// How many runs its schedule makes, where it says.
    pub count: Option<u64>,
    /// What its agent is told when a run ends, in place of the usual.
    pub notification: Option<String>,
    /// When it was made.
    pub created: DateTime<Utc>,
    /// When it is first due.
    pub next: DateTime<Utc>,
}

/// A job.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    /// Its id: rule 1.
    pub id: u64,
    /// The tool it calls, by the name its agent sees.
    pub tool: String,
    /// What the tool is called with.
    pub arguments: JsonObject,
    /// When it runs, as a cron expression, where it has a schedule.
    pub cron: Option<String>,
    /// How many runs its schedule makes, where it says.
    pub count: Option<u64>,
    /// What its agent is told when a run ends, in place of the usual.
    pub notification: Option<String>,
    /// When it was made.
    pub created: DateTime<Utc>,
    /// How many runs it has begun.
    pub made: u64,
    /// How many times it came due while a run was in progress.
    pub skipped: u64,
    /// When it is next due: rule 2.
    pub next: Option<DateTime<Utc>>,
    /// When the run in progress began: rule 3.
    pub started: Option<DateTime<Utc>>,
    /// When its last run began, in progress or not.
    pub last_started: Option<DateTime<Utc>>,
    /// How many results of it are not read.
    pub unread: u64,
}

/// A result: rule 4.
#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    /// Which of the job's runs it is of, the first being 1.
    pub run: u64,
    /// When the call began.
    pub started: DateTime<Utc>,
    /// When the call ended.
    pub finished: DateTime<Utc>,
    /// Whether the call failed.
    pub error: bool,
    /// What the tool answered, or why there is no answer.
    pub content: Vec<ContentBlock>,
}

/// What a database's failure says.
pub fn failed(error: sqlx::Error) -> String {
    format!("the database could not be used: {error}")
}

/// A count or an id, as the database holds it.
fn signed(number: u64) -> i64 {
    i64::try_from(number).unwrap_or(i64::MAX)
}

/// A count or an id, as the database gives it.
fn unsigned(number: i64) -> u64 {
    u64::try_from(number).unwrap_or_default()
}

/// The pool, made and its tables ensured on first use. A failure
/// leaves nothing behind, so the next use tries again.
#[derive(Default)]
pub struct Store {
    /// Where the database is, where it is not the proxy's.
    at: Option<String>,
    instance: OnceCell<PgPool>,
}

impl Store {
    /// A store on the database at `url`, and not on the proxy's.
    #[cfg(test)]
    pub fn at(url: String) -> Store {
        Store { at: Some(url), instance: OnceCell::new() }
    }

    /// This instance's database.
    pub async fn instance(&self, client: &Client) -> Result<&PgPool, String> {
        self.instance
            .get_or_try_init(|| async {
                let url = self.at.clone().unwrap_or_else(|| client.postgres_url(Scope::Instance));
                let pool = PgPoolOptions::new().max_connections(4).connect(&url).await?;
                for table in TABLES {
                    let mut attempt = 1;
                    loop {
                        match sqlx::query(table).execute(&pool).await {
                            Ok(_) => break,
                            Err(error) if attempt == ENSURED => return Err(error),
                            Err(_) => attempt += 1,
                        }
                    }
                }
                Ok(pool)
            })
            .await
            .map_err(failed)
    }
}

/// What every read of a job selects.
const JOB: &str = "select j.*, (select count(*) from results r where r.job = j.id) as unread from jobs j";

/// A row, read as a job.
fn job(row: &PgRow) -> Result<Job, String> {
    let number = |name: &str| row.try_get::<i64, _>(name).map(unsigned).map_err(failed);
    let maybe = |name: &str| row.try_get::<Option<i64>, _>(name).map(|number| number.map(unsigned)).map_err(failed);
    let time = |name: &str| row.try_get::<Option<DateTime<Utc>>, _>(name).map_err(failed);
    let Json(arguments): Json<JsonObject> = row.try_get("arguments").map_err(failed)?;
    Ok(Job {
        id: number("id")?,
        tool: row.try_get("tool").map_err(failed)?,
        arguments,
        cron: row.try_get("cron").map_err(failed)?,
        count: maybe("runs")?,
        notification: row.try_get("notification").map_err(failed)?,
        created: row.try_get("created").map_err(failed)?,
        made: number("made")?,
        skipped: number("skipped")?,
        next: time("next_at")?,
        started: time("started")?,
        last_started: time("last_started")?,
        unread: number("unread")?,
    })
}

/// Keep a job, where there are fewer than `most`. Answers its id, or
/// nothing where there are `most` already: rule 1.
pub async fn insert(instance: &PgPool, new: &New, most: i64) -> Result<Option<u64>, String> {
    let row = sqlx::query(
        "insert into jobs (id, tool, arguments, cron, runs, notification, created, next_at) \
         select nextval('job_ids'), $1, $2, $3, $4, $5, $6, $7 where (select count(*) from jobs) < $8 returning id",
    )
    .bind(&new.tool)
    .bind(Json(&new.arguments))
    .bind(&new.cron)
    .bind(new.count.map(signed))
    .bind(&new.notification)
    .bind(new.created)
    .bind(new.next)
    .bind(most)
    .fetch_optional(instance)
    .await
    .map_err(failed)?;
    row.map(|row| row.try_get::<i64, _>("id").map(unsigned).map_err(failed)).transpose()
}

/// The job `id`, where there is one.
pub async fn get(instance: &PgPool, id: u64) -> Result<Option<Job>, String> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!("{JOB} where j.id = $1"))).bind(signed(id)).fetch_optional(instance).await.map_err(failed)?;
    row.as_ref().map(job).transpose()
}

/// Every job, by id.
pub async fn list(instance: &PgPool) -> Result<Vec<Job>, String> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!("{JOB} order by j.id"))).fetch_all(instance).await.map_err(failed)?;
    rows.iter().map(job).collect()
}

/// The jobs that are due at `now`, the longest due first: rule 2.
pub async fn due(instance: &PgPool, now: DateTime<Utc>) -> Result<Vec<Job>, String> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!("{JOB} where j.next_at <= $1 order by j.next_at, j.id"))).bind(now).fetch_all(instance).await.map_err(failed)?;
    rows.iter().map(job).collect()
}

/// The jobs a run of which was in progress: rule 3.
pub async fn interrupted(instance: &PgPool) -> Result<Vec<Job>, String> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!("{JOB} where j.started is not null order by j.id"))).fetch_all(instance).await.map_err(failed)?;
    rows.iter().map(job).collect()
}

/// The timezone of the machine the civilization runs on, by its name, and
/// what a clock there reads at `now`.
///
/// A container has no timezone but UTC, and nothing tells it another.
/// The database does: its server is the civilization's own, on the civilization's
/// machine, and was set up with that machine's timezone, which it
/// states as `log_timezone`. A connection's own `TimeZone` is not it:
/// that is whatever the client set.
pub async fn zone(instance: &PgPool, now: DateTime<Utc>) -> Result<(String, NaiveDateTime), String> {
    let row = sqlx::query("select current_setting('log_timezone') as zone, ($1::timestamptz at time zone current_setting('log_timezone')) as local").bind(now).fetch_one(instance).await.map_err(failed)?;
    Ok((row.try_get("zone").map_err(failed)?, row.try_get("local").map_err(failed)?))
}

/// When the first job is next due, where one is: rule 2.
pub async fn earliest(instance: &PgPool) -> Result<Option<DateTime<Utc>>, String> {
    sqlx::query("select min(next_at) as earliest from jobs").fetch_one(instance).await.map_err(failed)?.try_get("earliest").map_err(failed)
}

/// A run of the job `id` begins at `now`, and it is next due at
/// `next`: rules 2 and 3.
pub async fn begin(instance: &PgPool, id: u64, now: DateTime<Utc>, next: Option<DateTime<Utc>>) -> Result<(), String> {
    sqlx::query("update jobs set started = $2, last_started = $2, made = made + 1, next_at = $3 where id = $1").bind(signed(id)).bind(now).bind(next).execute(instance).await.map_err(failed)?;
    Ok(())
}

/// The job `id` came due while a run of it was in progress: it is
/// next due at `next`, and nothing else changes.
pub async fn skip(instance: &PgPool, id: u64, next: Option<DateTime<Utc>>) -> Result<(), String> {
    sqlx::query("update jobs set skipped = skipped + 1, next_at = $2 where id = $1").bind(signed(id)).bind(next).execute(instance).await.map_err(failed)?;
    Ok(())
}

/// The run in progress of the job `id` ended, with `kept`: rules 3 and
/// 4. Answers whether there is such a job: rule 6.
pub async fn finish(instance: &PgPool, id: u64, kept: &Kept) -> Result<bool, String> {
    let mut all = instance.begin().await.map_err(failed)?;
    if sqlx::query("update jobs set started = null where id = $1 returning id").bind(signed(id)).fetch_optional(&mut *all).await.map_err(failed)?.is_none() {
        return Ok(false);
    }
    sqlx::query("insert into results (job, run, started, finished, error, content) values ($1, $2, $3, $4, $5, $6) on conflict (job, run) do nothing")
        .bind(signed(id))
        .bind(signed(kept.run))
        .bind(kept.started)
        .bind(kept.finished)
        .bind(kept.error)
        .bind(Json(&kept.content))
        .execute(&mut *all)
        .await
        .map_err(failed)?;
    sqlx::query("delete from results where job = $1 and run not in (select run from results where job = $1 order by run desc limit $2)").bind(signed(id)).bind(KEPT).execute(&mut *all).await.map_err(failed)?;
    all.commit().await.map_err(failed)?;
    Ok(true)
}

/// Take the oldest result of the job `id`, where it has one: rule 5.
pub async fn take(instance: &PgPool, id: u64) -> Result<Option<Kept>, String> {
    let row = sqlx::query("delete from results where job = $1 and run = (select min(run) from results where job = $1) returning run, started, finished, error, content").bind(signed(id)).fetch_optional(instance).await.map_err(failed)?;
    row.map(|row| {
        let Json(content): Json<Vec<ContentBlock>> = row.try_get("content").map_err(failed)?;
        Ok(Kept { run: row.try_get::<i64, _>("run").map(unsigned).map_err(failed)?, started: row.try_get("started").map_err(failed)?, finished: row.try_get("finished").map_err(failed)?, error: row.try_get("error").map_err(failed)?, content })
    })
    .transpose()
}

/// Remove the job `id` where nothing is left of it: it is not due
/// again, no run of it is in progress, and it has no result. Answers
/// whether it was removed.
pub async fn spent(instance: &PgPool, id: u64) -> Result<bool, String> {
    let done = sqlx::query("delete from jobs where id = $1 and next_at is null and started is null and not exists (select 1 from results where job = $1)").bind(signed(id)).execute(instance).await.map_err(failed)?;
    Ok(done.rows_affected() == 1)
}

/// Remove the job `id`, and its results: rule 6. Answers whether there
/// was one.
pub async fn remove(instance: &PgPool, id: u64) -> Result<bool, String> {
    let mut all = instance.begin().await.map_err(failed)?;
    sqlx::query("delete from results where job = $1").bind(signed(id)).execute(&mut *all).await.map_err(failed)?;
    let done = sqlx::query("delete from jobs where id = $1").bind(signed(id)).execute(&mut *all).await.map_err(failed)?;
    all.commit().await.map_err(failed)?;
    Ok(done.rows_affected() == 1)
}

/// A database of its own for a test, on the server
/// `BACKGROUND_TEST_POSTGRES` names: the URL of one whose `postgres`
/// database may be used to make others, as
/// `postgres://user@127.0.0.1:5432`. Without it, nothing: the test
/// that asks tests nothing.
#[cfg(test)]
pub async fn fresh(what: &str) -> Option<String> {
    let url = std::env::var("BACKGROUND_TEST_POSTGRES").ok()?;
    let admin = PgPool::connect(&format!("{url}/postgres")).await.expect("the server");
    let name = format!("background_{what}_{}", std::process::id());
    sqlx::query(sqlx::AssertSqlSafe(format!("create database {name}"))).execute(&admin).await.expect("a database");
    Some(format!("{url}/{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A whole second, `seconds` after a fixed one.
    fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + seconds, 0).expect("a time")
    }

    fn new(tool: &str) -> New {
        New { tool: tool.to_string(), arguments: JsonObject::new(), cron: Some("* * * * *".to_string()), count: Some(3), notification: Some("Look.".to_string()), created: at(0), next: at(0) }
    }

    fn kept(run: u64) -> Kept {
        Kept { run, started: at(0), finished: at(5), error: run == 2, content: vec![ContentBlock::text(format!("run {run}"))] }
    }

    /// Everything this asks of the database, against a real one: run
    /// with `BACKGROUND_TEST_POSTGRES` set. Without it, nothing is
    /// tested here.
    #[test]
    fn a_job_is_kept_begun_finished_read_and_removed() {
        tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("a runtime").block_on(async {
            let Some(url) = fresh("store").await else { return };
            let client = Client::default();
            let store = Store::at(url.clone());
            let instance = store.instance(&client).await.expect("the database");
            // Rule 1, and no more than the most.
            assert_eq!((insert(instance, &new("first"), 2).await, insert(instance, &new("second"), 2).await, insert(instance, &new("third"), 2).await), (Ok(Some(0)), Ok(Some(1)), Ok(None)));
            let job = get(instance, 0).await.expect("read").expect("there");
            assert_eq!((job.tool.as_str(), job.cron.as_deref(), job.count, job.notification.as_deref(), job.created, job.next), ("first", Some("* * * * *"), Some(3), Some("Look."), at(0), Some(at(0))));
            assert_eq!((job.made, job.skipped, job.started, job.last_started, job.unread), (0, 0, None, None, 0));
            // Rule 2.
            assert_eq!(due(instance, at(-1)).await.expect("due").len(), 0);
            assert_eq!(due(instance, at(0)).await.expect("due").iter().map(|job| job.id).collect::<Vec<_>>(), [0, 1]);
            assert_eq!(earliest(instance).await, Ok(Some(at(0))));
            // Rule 3.
            begin(instance, 0, at(0), Some(at(60))).await.expect("begun");
            skip(instance, 0, Some(at(120))).await.expect("skipped");
            let job = get(instance, 0).await.expect("read").expect("there");
            assert_eq!((job.made, job.skipped, job.started, job.last_started, job.next), (1, 1, Some(at(0)), Some(at(0)), Some(at(120))));
            assert_eq!(interrupted(instance).await.expect("interrupted").iter().map(|job| job.id).collect::<Vec<_>>(), [0]);
            // Rule 4: the newest are kept.
            for run in 1..=12 {
                assert_eq!(finish(instance, 0, &kept(run)).await, Ok(true));
            }
            let job = get(instance, 0).await.expect("read").expect("there");
            assert_eq!((job.started, job.last_started, job.unread), (None, Some(at(0)), 10));
            // Rule 5, and kept from one start to the next.
            let again = Store::at(url);
            let instance = again.instance(&client).await.expect("the database");
            assert_eq!(take(instance, 0).await, Ok(Some(kept(3))));
            assert_eq!(take(instance, 0).await.expect("taken").map(|kept| kept.run), Some(4));
            assert_eq!(take(instance, 1).await, Ok(None));
            // Nothing is left of a job only once it is not due, not running and read.
            assert_eq!(spent(instance, 0).await, Ok(false));
            // Rule 6.
            assert_eq!((remove(instance, 0).await, remove(instance, 0).await, finish(instance, 0, &kept(13)).await, take(instance, 0).await), (Ok(true), Ok(false), Ok(false), Ok(None)));
            begin(instance, 1, at(0), None).await.expect("begun");
            assert_eq!((spent(instance, 1).await, finish(instance, 1, &kept(1)).await, spent(instance, 1).await), (Ok(false), Ok(true), Ok(false)));
            assert_eq!((take(instance, 1).await.expect("taken").map(|kept| kept.run), spent(instance, 1).await, list(instance).await), (Some(1), Ok(true), Ok(Vec::new())));
            // Rule 1: an id is not used again, and a job that was
            // refused took none.
            assert_eq!(insert(instance, &new("fourth"), 2).await, Ok(Some(2)));
        });
    }
}
