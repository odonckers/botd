---
title: Heme
description: Heme handles model turns and tool calls. Follow a request from a bot to a tool and learn where to check the result.
mode: custom
---

<div class="botd-home">

## How a turn runs

Heme is a [harness](./harnesses.md). It sends your message to a model and handles the tool calls the model requests.

When a tool asks for permission, [botd](./botd.md) records your decision. Check the tool result to see whether the action succeeded.

Heme is experimental and based on the [OpenCode runner](https://github.com/odonckers/opencode).

[Follow a turn](./turn-lifecycle.md) · [All guides](./index.md)

</div>
