# Background

Background for [Diverge](https://github.com/divergenetwork/Diverge):
the tool an agent has its own tool calls made with, in the background,
once or on a schedule.

| | |
|---|---|
| **Image** | [`registry.diverge.network/diverge/background`](https://diverge.network/registry/diverge/background) |
| **Folder** | [`Background`](Background) |
| **Document** | [`Background/.diverge/DIVERGE.md`](Background/.diverge/DIVERGE.md) |

## Building and testing

```sh
cargo test --locked
podman build -f Background/Containerfile .
```
