---
title: botmemd
description: "botmemd, the memory server that ships with botd and runs beside it: where it keeps its files, and how it fills a priming for a bot."
---

botmemd is the memory server that comes with botd. It runs as its own process, beside `botd`, and speaks the [memory protocol](./protocol.md). botd uses it unless `memory.server` names another server.

It is deliberately simple. It serves one person and their bots on one machine, keeps every memory as a Markdown file you can read and edit, and fills each priming by the rules on this page. For memory shared between people, or memory that consolidates and fades, use a server built for it, such as [Mordant](https://github.com/TextorHQ/mordant).

## Running it

```sh
botmemd                      # run in the foreground
botmemd service install      # run as a user service: systemd on Linux, launchd on macOS
botmemd service uninstall
botd status                  # shows botd and botmemd: running or not, socket, data folder
```

`botd service install` installs botmemd's service as well, unless `memory.server` names another server. To turn botmemd off, set `memory.server` and run `botmemd service uninstall`.

botmemd listens on `$XDG_RUNTIME_DIR/botd/memory.sock` (or `$XDG_STATE_HOME/botd/run/memory.sock` when that variable is unset), readable and writable by you only. It opens no TCP port and makes no network connection.

## Where everything is

| Path | What it holds | Safe to delete |
| --- | --- | --- |
| `$XDG_DATA_HOME/botd/memory/minds/<mind>/` | One Markdown file per memory. `<mind>` is a bot's name, or `person`. | No. These are the memories. |
| `$XDG_DATA_HOME/botd/memory/minds/<mind>/forgotten/` | Memories you forgot. Move a file back to restore it. | Yes, to delete them for good. |
| `$XDG_STATE_HOME/botd/memory/primings.jsonl` | One line per priming: its decision id, agent, time, context hash and the ids and refs of its items. Never the event's text. | Yes. Citations in turns recorded later can no longer be matched to the primings before. |
| `$XDG_CACHE_HOME/botd/memory/index.db` | The search index and citation counts. | Yes. It is rebuilt from the files. |

The files are the record. The index is built from them: when it is missing, out of date, or older than a file, botmemd reads the files again. Before each call, botmemd checks each mind's folder for files added, changed or removed, so an edit you make by hand is what the next priming sees.

Each file is in the memory protocol's [file format](./protocol.md#the-file-format): TOML front matter between `+++` lines, then the content. A new file is named `<id>.md`. You can name your own files anything that ends in `.md`, and leave `id` out: botmemd then derives a stable id from the file's path. A file with no `recorded_at` was recorded when it last changed, so before an edit or a pin rewrites it, botmemd writes that time into its front matter. botmemd reads the files at the top of a mind's folder, and skips names that start with a dot. An imported file with no id gets one derived from `botmemd:import/<mind>/<path>`, apart from the ids of files in the mind. A new memory is written as `<id>.md`, and an import refuses it when a file of that name is already there. A file that does not parse, or whose id another file in the mind already has, is skipped and named in botmemd's log.

When a turn's record cites refs, botmemd resolves them against that priming's line in `primings.jsonl` and writes the ids into the episode's front matter as `cited_ids`. Citation counts are read from those.

## How a priming is filled

botmemd fills Priming's three layers in order: standing, cued, recent. A memory shown in one layer is not shown in a later one. A memory whose `valid_to` has passed is shown in no layer, except an intent, which stays and is marked overdue.

Every memory in the agent's mind and in the person's mind may be shown, since you are the only reader of every channel. When both minds hold a memory with the same id, as after importing one mind into the other, the priming shows the agent's.

### Standing

1. Pinned memories, oldest first.
2. The agent's traits, oldest first.

Standing is filled in that fixed order and stops at the first memory that does not fit its budget, so the same memories drop every time. Nothing in it depends on the event.

### Cued

botmemd searches with the first `search_chars` characters of the event. It splits them into words of letters and digits, folds them to lower case, and drops words shorter than three letters and the common English words in [`stopwords.txt`](https://github.com/odonckers/botd/blob/main/crates/botmemd/src/stopwords.txt). A memory matches when its content holds any word left. An event with no words left brings no matches.

Each match is ranked by

```text
score = relevance × (1 + citation_weight / 100 × Σ 0.5 ^ (age / citation_half_life))
```

where `relevance` is SQLite FTS5's BM25 score (k1 = 1.2, b = 0.75), negated so higher is better, and the sum runs over every episode that cited the memory, with `age` the time since that episode was recorded. A memory never cited has a weight of 1.

The layer holds facts, episodes and intents. It takes, in this order:

1. the best match,
2. the newest memory about a person in the event's `subject_ids`,
3. the other matches, best first,
4. the other memories about those people, newest first.

A match's `why` is `matches_event`. A memory about the people is `about_these_people`, or `open_promise` when it is an intent.

A memory that does not fit is skipped, and the smaller ones after it are tried.

### Recent

1. The agent's own episodes recorded within `recent_window`, newest first.
2. Intents due within `due_window`, or overdue, soonest due first.

A memory that does not fit is skipped, and the smaller ones after it are tried.

### Refs

A memory's ref is the shortest prefix of its id's hex digits, eight or more, that no other memory in the agent's and the person's minds shares. It stays the same across primings until a new memory shares its first digits.

## Settings

botmemd reads the `[botmemd]` table of botd's `config.toml` at start. See [Configuration](../configuration.md#botmemd).

| Key | Default | Meaning |
| --- | --- | --- |
| `citation_weight` | `50` | Percent of weight each fresh citation adds to a match. `0` ranks by text alone. |
| `citation_half_life` | `"30d"` | How long until a citation counts half. |
| `recent_window` | `"14d"` | How far back the recent layer reaches. |
| `due_window` | `"7d"` | How soon an intent must fall due to be recent. |
| `search_chars` | `1000` | How much of the event is searched. |

## Priming rules that need more than one reader

botmemd keeps every promise Priming makes of a memory server. Because it serves one person, a few hold without any work:

- **M1 to M3, the read check.** Every channel's only reader is you, and you may see every memory, so nothing is filtered and `left_out` counts every memory that did not fit.
- **M9, unknown channels.** botmemd accepts any `channel_id` and records it on the memories written in it. It keeps no list of channels or their members, so no channel is unknown.
- **The `author` attribute.** Every memory is yours or your bot's, so botmemd never sets it.
- **Shared minds.** botmemd has none, so it never sets `mind` and `mind_name`.

`policy_version` is `botmemd.one-reader.v1`.
