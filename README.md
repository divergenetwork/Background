# Background

Background for [Diverge](https://github.com/divergenetwork/Diverge):
the tool an agent has its own tool calls made with, in the background,
once or on a schedule.

| | |
|---|---|
| **Image** | [`registry.diverge.network/diverge/background`](https://diverge.network/registry/diverge/background) |
| **Folder** | [`Background`](Background) |
| **Document** | [`Background/.diverge/DIVERGE.md`](Background/.diverge/DIVERGE.md) |

A job is one call of one of the agent's own tools, which Background
makes for it, as it, so the agent does not wait: once now, once later,
or again and again on a schedule.

| tool | what it does |
|---|---|
| `create_job` | has one of the agent's tools called in the background, once or on a schedule |
| `list_jobs` | the jobs, by id |
| `read_job` | reads the oldest unread result of a job, with when its call started and finished |
| `delete_job` | deletes a job, and stops its call in progress |
| `get_time` | the time now, in UTC and where the daemon runs, to write a `cron` by |

When a run ends the agent is sent a message: the job's `notification`,
exactly as it was given, or `Job N has finished`. Each agent has a
Background of its own, which runs for as long as the agent exists. The
[document](Background/.diverge/DIVERGE.md) says the rest.

## Building and testing

```sh
cargo test --locked
podman build -f Background/Containerfile .
```
