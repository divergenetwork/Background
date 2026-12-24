---
{
  "type": "tool",
  "name": "background",
  "description": "Lets an agent have its own tool calls made in the background: once now, once later, or again and again on a schedule.",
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

Lets an agent have its own tool calls made in the background: once
now, once later, or again and again on a schedule. The agent does not
wait for the call. It is sent a message when the call has ended, and
then reads what the tool answered.

## Setting it up

The tool takes no arguments. Make its template, and give it to each
agent that is to have it:

```bash
diverge run tools templates create '{
  "image": {"digest": "sha256:<this image's digest>",
            "references": [{"registry": "registry.diverge.network", "name": "diverge/background"}]},
  "extra_memory": 0,
  "extra_disk": 0,
  "arguments": {}
}'
# {"created":"<tool template id>"}
diverge run agents edit '{"agent":{"name":"<agent>"},"patch":[{"op":"add","path":"/tools/<tool template id>","value":{}}]}'
```

- **Each agent has a Background of its own**, with its own jobs. One
  template serves them all.
- **It runs for as long as the agent has it**, since a job comes due
  while nothing is asked of it. It takes 128 MiB of memory and 1 GiB
  of disk on your provider for that long.

## What an agent does with it

An agent sees each tool as `background_<name>`.

| tool | what it does |
|---|---|
| `create_job` | has one of the agent's tools called in the background, once or on a schedule |
| `list_jobs` | the jobs: each one's state, how often it ran, when it is next due, and how many results wait |
| `read_job` | reads the oldest unread result of a job |
| `delete_job` | deletes a job, and stops its call in progress |
| `get_time` | the time now, in UTC and where the civilization runs |

A **job** is one call of one of the agent's own tools, by the name the
agent calls it by, with the arguments the agent gives.

- **A job with no schedule runs once, now.**
- **A schedule is a cron expression of five fields, in UTC**: minute,
  hour, day of the month, month, day of the week.

  | `cron` | runs |
  |---|---|
  | `0 * * * *` | every hour, on the hour |
  | `*/15 * * * *` | every quarter of an hour |
  | `0 9 * * *` | every day at 09:00 UTC |
  | `30 14 * * 1-5` | Monday to Friday at 14:30 UTC |

  A schedule does not follow summer time: a job keeps its UTC times.
- **A job runs until it is deleted**, or for as many runs as the agent
  asked for.
- **An agent has at most 64 jobs**, and a job keeps its 10 newest
  unread results.

## When a run ends

The agent is sent a chat message, which starts it if it is not
running. It says which job:

```text
<Background>
Job 3 has finished
</Background>
```

or, where the agent gave the job a notification, exactly that:

```text
<Background>
The report is ready. Read it.
</Background>
```

One is sent for every run that ends, whether the call failed or not.

## What to know

- **The call is made as the agent.** It is served from the tools the
  agent has, and is in the agent's log as its own. A job may call any
  tool the agent has.
- **The agent's container is kept up while a call is in progress**,
  and so is the tool that is called.
- **No call is given up on.** It lasts until the tool answers or the
  job is deleted.
- **One run of a job at a time.** A job that comes due while a run of
  it is still going skips that time.
- **Times that passed while the tool was stopped are not made up.** A
  job that is overdue runs once, and is next due at its next time.
- **A run cut off because the tool was stopped is a failed run**, and
  its result says so.
- **A tool's name is not checked when the job is made.** A name that
  is no tool of the agent's is a run that fails.
- **It has not been run against a live civilization yet.** Its tests play
  the civilization's part.

## What it is allowed to do

Two things, over the agent that has it and no other:

- **Call the agent's tools as the agent**, which is how a job runs.
- **Send the agent a message**, which is how it is told a run ended.

## What it keeps

The agent's jobs and their unread results, for as long as the agent
has the tool. Take the tool from the agent, or delete the agent, and
they are gone.

Source: [github.com/divergenetwork/Background](https://github.com/divergenetwork/Background).
