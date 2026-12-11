---
{
  "type": "tool",
  "name": "background",
  "description": "A tool an agent has its own tool calls made with, in the background: once now, once later, or again and again on a schedule.",
  "schema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "title": "Arguments",
    "description": "The arguments a tool of this image is made with: none.",
    "type": "object",
    "additionalProperties": false
  },
  "memory": 134217728,
  "disk": 1073741824,
  "mode": "eager",
  "scope": "instance"
}
---

# Background

The tool an agent has its own tool calls made with, in the background.
Source:
[github.com/divergenetwork/Background](https://github.com/divergenetwork/Background).

A **job** is one call of one of the agent's own tools. Background
makes the call for the agent, so the agent does not wait for it: once
now, once later, or again and again on a schedule. When a run ends the
agent is sent a message, and reads what the tool answered.

Each agent has a Background of its own. The image's `scope` is
`instance`: declared by an agent's image, it is that agent's alone,
and so are its jobs. Its `mode` is `eager`: it runs for as long as its
agent exists, since a job comes due while nothing is asked of it.

## Adding it to your agents

Background is a dependency tool. An agent's image declares it:

```json
{
  "image": { "digest": "sha256:…", "references": [{ "registry": "registry.diverge.network", "name": "diverge/background" }] },
  "extra_memory": 0,
  "extra_disk": 0,
  "arguments": {}
}
```

- **Arguments:** none, `{}`.
- **It is an agent's, and nothing else.** A standalone tool of this
  image does not start, and neither does one declared with the scope
  `template`.
- **Permissions:** Background asks for what it needs itself. An agent
  declares none for it.

## Tools

| tool | what it does |
|---|---|
| `create_job` | has one of the agent's tools called in the background, once or on a schedule |
| `list_jobs` | the jobs, by id |
| `read_job` | reads the oldest unread result of a job |
| `delete_job` | deletes a job, and stops its call in progress |
| `get_time` | the time now, in UTC and where the daemon runs, to write a `cron` by |

### `create_job`

```json
{
  "tool": "x_psychological_operations_run_psyop",
  "arguments": { "name": "eth" },
  "cron": "0 * * * *",
  "count": 24,
  "notification": "The psyop eth ran. Read the queue."
}
```

- **`tool`** is one of the agent's own tools, by the name the agent
  calls it by. It is not checked when the job is made: a name that is
  no tool's is a run that fails.
- **`arguments`** is what the tool is called with: `{}` where absent.
- **With no `cron` the job runs once, now.**
- **`cron`** is a cron expression of five fields: minute, hour, day of
  the month, month, day of the week. Its times are UTC.

  | `cron` | runs |
  |---|---|
  | `0 * * * *` | every hour, on the hour |
  | `*/15 * * * *` | every quarter of an hour |
  | `0 9 * * *` | every day at 09:00 UTC |
  | `30 14 * * 1-5` | Monday to Friday at 14:30 UTC |
  | `0 9 12 12 *` | on the 12th of December at 09:00 UTC |

  - The job runs at each time the expression names, and the first is
    the next one after the job is made.
  - An expression of six or seven fields, with seconds or a year, is
    refused, and so is one that names no time to come.
- **`count`** is how many runs the schedule makes. It is refused
  without `cron`. With `count` 1 the job runs once, at the next time
  `cron` names. Absent, the job runs until it is deleted.
- **`notification`** is what the agent is told when a run ends, in
  place of the usual: see [the message](#the-message). It is 2000
  characters at most.
- **It answers at once**, with the job as `list_jobs` states it, and
  never waits for a run.
- **At most 64 jobs.** One more is refused.

### `list_jobs`

It takes `after`, `before` and `count`, each optional, and answers
`jobs`, by id, with `more_before` and `more_after`. It answers 50
where `count` is absent.

```json
{ "jobs": [
  { "id": 3, "tool": "x_psychological_operations_run_psyop", "arguments": { "name": "eth" },
    "cron": "0 * * * *", "count": 24,
    "notification": "The psyop eth ran. Read the queue.", "created": "2026-12-11T20:15:02.114Z",
    "state": "running", "runs": 2, "runs_left": 22, "started": "2026-12-12T10:00:00.031Z",
    "last_started": "2026-12-12T10:00:00.031Z", "next": "2026-12-12T11:00:00Z", "unread": 1 }
], "more_before": false, "more_after": false }
```

- **`state`** is `running` while a call is in progress, `scheduled`
  while the job is due again, and `finished` where only its results
  are left to read.
- **`runs`** is how many runs were begun, and `runs_left` how many are
  to come, where the job has a `count`.
- **`skipped`** is how many times the job came due while a run of it
  was in progress, where any.
- **`started`** is when the run in progress began, `last_started` when
  the last run began, and `next` when the job is next due.
- **`unread`** is how many results wait to be read.

### `read_job`

```json
{ "id": 3 }
```

It answers content: first a text block that says of the result, then
what the tool answered, as it answered it.

```json
{ "id": 3, "run": 1, "tool": "x_psychological_operations_run_psyop", "started": "2026-12-12T09:00:00.027Z", "finished": "2026-12-12T09:04:11.530Z", "error": false, "unread": 0, "ended": false }
```

- **`started`** is when the call began, and **`finished`** when it
  ended.
- **`error`** says the call failed: the tool said so, or no answer
  came back, and the content says why.
- **A result is read once**, the oldest first. `unread` is how many
  more of the job wait.
- **A job keeps its 10 newest unread results.** An older one is
  dropped.
- **`ended`** says the job is gone: it had no run left, and this was
  its last result.
- **A job with no result yet** is an error, which says that it runs
  now, or when it runs next.

### `delete_job`

```json
{ "id": 3 }
```

- **A call in progress is stopped**: Background closes its connection
  as the agent, which ends the call at the daemon. What the called
  tool had done by then is done.
- **The job runs no more, and its unread results are dropped.**
- **It answers** the `id`, `deleted`, and `stopped`, whether a call
  was in progress.

### `get_time`

It takes nothing, and answers the time now:

```json
{ "utc": "2026-12-12T15:04:09Z", "local": "2026-12-12T09:04:09-06:00", "timezone": "America/Chicago" }
```

- **`utc`** is the time in UTC, which is what a `cron` is read in.
- **`local`** is the same moment on the machine the daemon runs on,
  with its offset from UTC, and **`timezone`** is that machine's
  zone, by name.
- **A local time is made a UTC one by taking the offset away.** Where
  `local` ends `-06:00`, 09:00 local is 15:00 UTC, which
  `0 15 * * *` names.
- **A `cron` does not follow summer time.** Where the zone has it, the
  offset changes with it, and a job keeps its UTC times.
- **The zone is the daemon's machine's**, which may not be where the
  agent's people are. A container has no timezone but UTC, and
  nothing tells it another. Background reads the zone from its
  database, whose server is the daemon's own and was set up with that
  machine's timezone.

## The message

When a run ends, Background sends its agent a chat message. Without a
`notification` it says which job:

```text
<Background>
Job 3 has finished
</Background>
```

With one, it says the notification, exactly as it was given, and
nothing else:

```text
<Background>
The psyop eth ran. Read the queue.
</Background>
```

- **One is sent for each run that ends**, whether the call failed or
  not. `read_job` says which.
- **An agent that is not running is started by it**, as by any
  message.
- **A deleted job sends none.**

## How a job runs

- **The call is made as the agent.** Background connects to the daemon
  as its agent, and the daemon serves the call exactly as it serves
  one the agent's own container makes: from the tools the agent has,
  by the names the agent sees, logged as the agent's.
- **The agent's container is held up while a call is in progress**,
  and so is the tool that is called. That is the daemon's rule for a
  connection as an agent. It does not make the agent active.
- **No call is given up on.** It lasts until the tool answers, the
  daemon ends it, or the job is deleted.
- **One run of a job at a time.** A job that comes due while a run of
  it is still going skips that time.
- **A schedule keeps to its times**, however long a run takes and
  however late one began.
- **Times that passed while Background was stopped are not made up.**
  A job that is overdue runs once, and is next due at its next time.
- **A run that Background's stopping cut off is a failed run.** Its
  result says so when Background next starts, with the time it
  started as `finished`.
- **A job may call any tool the agent has**, Background's own among
  them.

## What it keeps

The agent's jobs and their unread results, in the instance's database.
They go with the agent. A job's id counts up from 0 and is never used
again.

## What it needs

128 MiB of memory and 1 GiB of disk, and no network.

Of the daemon, one grant, over the agent it is attached to and no
other:

```json
{ "agents": { "actions": ["connect", "message"], "within": "attached" } }
```

`connect` is how a job's call is made as the agent. `message` is how
the agent is told a run has ended.

## Not verified

The tool's tests play the daemon's part with a fake, and use a real
Postgres. Nothing here has been run against a daemon: that a tool is
let connect as the agent it is attached to, that a call made so
reaches the agent's tools under the names the agent sees, that closing
the connection ends a call in progress, and that the message reaches
the agent, are read from the SDK and not observed.
