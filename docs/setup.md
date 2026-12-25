---
title: Connect a model to botd
description: Connect botd to a local model in Ollama. Check the profile, test a reply and fix common connection errors before giving chief a task.
---

Use [current source](./install.md#build-from-source) for these steps. Check [which commands you have](./install.md) before changing any settings.

## Connect a model

Start Ollama on the machine running botd. Run `ollama list` and copy the name of an installed model that supports tools. If you prefer a hosted model or an agent you already use, see [Harnesses](./harnesses.md).

<a id="edit-the-files"></a>

Run `botd paths` to find `config.toml`. Create the file and its parent folder if needed. The default location is `~/.config/botd/config.toml`.

Replace `qwen3:8b` with the name you copied. If a table already exists, edit it in place. Changing the default affects new threads.

```toml
[providers.local]
api = "openai"
base_url = "http://127.0.0.1:11434/v1"
model = "qwen3:8b"

[profiles.desk]
harness = "botd"
provider = "local"

[threads]
default_model = "desk/default"
permission_mode = "approval_required"
```

The [provider](./harnesses.md#providers) holds the address and model. The `desk` profile connects botd to that provider. Here, `desk/default` selects the model you just named.

## Check the connection

Run `botd config check`. Look for `config.toml: ok`. Fix any reported errors before continuing.

Start `botd serve` and leave it running. If it’s already running, restart it after active work finishes. For an installed user service, use `botd service restart` instead.

In a second terminal on the same machine, run these checks outside a project.

```sh
botd status
botd bots
botd ask "Reply with just the word ready."
```

Look for `desk` on the sessions line and `chief` in the bot list. A reply such as `ready` confirms a model answered in a separate session.

- **Missing profile?** Check the startup output. Check that `provider` names the table you added under `providers`.
- **Connection refused?** If botd is running, check that Ollama is listening at the configured address.
- **Model rejected?** Check the full name and tag in `ollama list`. Check that the model accepts tools.

<a id="have-your-own-agent-run-botd"></a>

If you ask another agent to check the files, remember that an agent in your shell has your permissions. Keep credentials out of the conversation.

## Talk to chief

Open [botui](./clients.md#botui) with `botui attach chief`. Press **i** and wait for **INSERT**. Type “What can you help me with?” and press **Enter**. Wait for chief’s reply, then [give chief a task](./working-with-bots.md).
