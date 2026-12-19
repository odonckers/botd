---
title: Conversation files
description: The JSONL file Bitloop keeps a conversation in, so any program can read one, carry it on, roll it back or fork it.
---

> **Draft specification.** Conversation file version `1`. It can change before botd's first release. The reference implementation is the `bitloop` crate's `conversation` module.

Bitloop keeps each conversation as a file of its own: plain JSONL, one entry per line, that a person can read and any program can write. botd keeps one per thread, under `$XDG_DATA_HOME/botd/conversations/<profile>/<id>.jsonl`. A phone app that links Bitloop keeps its own wherever it likes. The format is the same everywhere, so a conversation can move between programs.

The shape follows pi's session files. Every entry names its parent, and the newest entry is the end of the conversation. Nothing is ever rewritten: a rollback is one more line that points back at an earlier entry.

## Lines

The file is UTF-8. Each line is one JSON object and ends with `\n`. Every line has these fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `id` | integer | The entry's number. The header is `0`, and each later line is one more than the line before it. |
| `parent` | integer or `null` | The entry this one continues. `null` only on the header. |
| `type` | string | What the entry is: `header`, `turn`, `message`, `rollback` or `summary`. |

The fields that `type` adds sit beside these, in the same object.

### `header`

The first line, and only the first.

| Field | Type | Meaning |
| --- | --- | --- |
| `version` | integer | The file format's version: `1`. |
| `conversation` | string | The conversation's id: 1 or more ASCII letters, digits and `-`, so it can only name a file in its folder. |
| `thread` | string | Which thread of the program that keeps the file this conversation serves. Opaque to Bitloop. botd writes its thread id. |

```json
{"id":0,"parent":null,"type":"header","version":1,"conversation":"3f2b9c1e-8f8a-4c39-9d0e-2b7c1a4e5d6f","thread":"019a2b3c-4d5e-7f60-8a9b-0c1d2e3f4a5b"}
```

### `turn`

Marks where one of the program's turns starts. The turn's entries follow, up to the next `turn` line.

| Field | Type | Meaning |
| --- | --- | --- |
| `turn` | string | The turn's id. Opaque to Bitloop. botd writes its turn id. |

### `message`

One message of the conversation, in no provider's wire format. `message.role` says which kind.

| `role` | Fields |
| --- | --- |
| `user` | `text`: what the person wrote. |
| `assistant` | `text`: the model's answer, maybe empty. `reasoning`: the model's reasoning, left out when empty. `tool_calls`: the calls the model made, left out when none. |
| `tool` | `call_id`: the call this answers. `name`: the tool's name. `content`: the tool's text. `is_error`: whether the call failed; `false` when left out. |

A tool call has `id`, `name`, and `arguments`, the JSON text the model wrote, kept as a string even when it does not parse.

```json
{"id":3,"parent":2,"type":"message","message":{"role":"assistant","text":"","tool_calls":[{"id":"call_1","name":"read","arguments":"{\"path\":\"README.md\"}"}]}}
{"id":4,"parent":3,"type":"message","message":{"role":"tool","call_id":"call_1","name":"read","content":"# botd\n...","is_error":false}}
```

### `rollback`

Has no fields of its own. Its `parent` is the entry the conversation now ends at, and the entries after that one on the old path are no longer part of it. They stay in the file.

### `summary`

| Field | Type | Meaning |
| --- | --- | --- |
| `text` | string | The model's summary of the conversation up to here. |

The next request starts from the latest summary instead of the entries before it.

## Reading

1. Read the lines in order. A blank line is skipped.
2. The first line that is not blank must be a `header`, or the file is not a conversation file.
3. The **leaf** is the last line's `id`.
4. The **path** is the leaf, its parent, that entry's parent, and so on back to the header, read in the other direction. When two lines share an `id`, the later one counts.
5. The **context**, what the model is sent, is built from the path:
   - When the path holds a `summary`, it starts with a user message, `The conversation so far, summarized by you earlier:` followed by a blank line and the summary's text, and takes only the messages after that summary.
   - Otherwise it is every `message` on the path, in order.
   - `turn` and `rollback` lines add nothing to it.
6. Every tool call in the context gets an answer. A call with no `tool` message for it before the next message that is not a tool message, or before the end, gets one in place: `{"role":"tool","call_id":<its id>,"name":<its name>,"content":"Interrupted: this call was not run.","is_error":true}`. A crash can leave a call unanswered, and a provider refuses a request that has one.

### A torn last line

A crash can cut the last line short. A reader drops a last line that does not parse, because nothing after it was ever written. A line that does not parse anywhere else makes the file unreadable.

A writer that carries the file on first cuts the torn line off the file. If the last byte is then not `\n`, it writes one, so the next entry starts a line of its own.

## Writing

- **Append only.** A writer adds lines at the end and never changes or removes one, except to cut a torn last line as above.
- **One line, then act.** A writer has each line on disk, flushed, before it acts on it: before it sends the context to the model, and before it runs a tool call it read from the model's answer.
- **New entries continue the leaf.** A new entry's `parent` is the leaf, and its `id` is one more than the last line's.

The operations a program offers come down to these lines:

| Operation | Lines |
| --- | --- |
| Start a conversation | A `header`, in a new file. |
| Start a turn | A `turn`, then the person's `message`. |
| Model answers | An `assistant` message, then a `tool` message for each call, in the order the model made them. |
| Steer mid-turn | A `user` message, before the next model call. |
| Interrupt | A `tool` message for every call not yet answered, saying the turn was interrupted. |
| Roll back to the end of a turn | A `rollback` whose `parent` is the last entry of that turn on the path: the entry before the next `turn` line, or the leaf for the newest turn. |
| Roll back to the start | A `rollback` whose `parent` is `0`. |
| Fork up to a turn | A new file: a new `header`, then a copy of every line on the path from the header's first child up to the end of that turn, with their `id` and `parent` kept. |
| Compact | A `summary` with the model's summary of the context. |

## Versions

A reader refuses a `version` it does not know. Version `1` only gains fields, and a reader ignores fields it does not know. A change that an older reader would misread raises the version.
