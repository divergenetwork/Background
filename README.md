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
or again and again on a schedule. When a run ends the agent is sent a
message, and reads what the tool answered.

The [document](Background/.diverge/DIVERGE.md) says how to give an
agent the tool, and what the agent can then do.

What follows is for building and releasing the image.

## Building and testing

```sh
cargo test --locked
podman build -f Background/Containerfile .
```
