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
