---
title: Commands
description: "Every command the botd binary takes: what each one does, the options it takes, and an example you can copy and run in your shell."
---

> These commands follow current source. For the bundled v0.2.0 CLI use [the versioned command reference](https://github.com/odonckers/botd/blob/v0.2.0/docs/commands.md). [Check your version](./install.md) before following an example.

Current source installs one program. `botd serve` runs the daemon, and every other command on this page is a client of it. The terminal UI is a program of its own, [botui](https://github.com/odonckers/pulse), and the memory server, [memd](https://github.com/odonckers/memd), has its own repository and its own commands.

A few rules hold for every command:

- `-c table.key=value` sets a [configuration](./configuration.md) key for one run. Repeat it for more keys.
- `--host <name>` runs the command against a daemon from [`[hosts]`](./configuration.md#hostsname), such as one on another machine, instead of the default host. `botd config`, `botd soul`, `botd paths`, `botd backup`, `botd restore`, `botd host`, `botd bridge`, `botd serve`, `botd service` and `botd status` work on this machine only and refuse it.
- An id, of a task, session, thread, decision, memory or step, can be given as a prefix of it when the prefix names one thing. Lists print the fewest digits that do, eight at least.
- A command that takes words (a prompt, a question, a thought) reads them from standard input when you give `-`, or give none and the input is not a terminal.
- `--json` prints JSON for scripts, where a command has it.
- Text a bot or an agent wrote prints with its control characters as spaces, so it cannot move your cursor or retitle your window.

## Manual pages

Every command and subcommand has a manual page, named as Git names its own: `man botd`, `man botd-run`, `man botd-config-set`, `man botd-service-install`. The install script, the Homebrew formula, the release archives and the container image install them. Each page lists its subcommands and options, and the exit status:

| Status | Meaning |
| ------ | ------- |
| 0 | Success. |
| 1 | The command failed. It says why on standard error. |
| 2 | The command line is not one the command takes. |
| 3 | A configuration file or variable does not match the schema. |
| 4 | `botd` found another botd holding the profile's lock. |

The pages are generated from the same definitions the commands parse, so they say what `--help` says. They live in [`man/man1`](https://github.com/odonckers/botd/tree/main/man/man1).

## `botd bots`

```sh
botd bots
botd bots --json   # names and ids, for scripts
```

On the local operator socket this is an administrative inventory of bots and their state. A bridge to the operator socket has the same access. For a paired host it lists the [public directory](./specs/wire/contacts.md) only. An older host without directory support returns an error. To add or change a bot, edit its [bot file](./configuration.md#bot-files); botd picks the change up from the bot's next turn.

## `botd ask`

```sh
botd ask "how do I undo the last git rebase?"
git log --oneline -20 | botd ask "which of these commits touched the release flow?"
botd ask --here "where does this crate read its config?"
```

Asks a quick question with no bot: nothing is filed as a task, and nothing goes into a bot's memory. Every ask is a session of its own, so you can come back to it. The answer prints as it arrives, and `botd ask` exits when the turn ends. When standard output is not a terminal, it prints only the finished answer as plain text, which is what a launcher wants.

By default an ask runs in a scratch folder under `$XDG_DATA_HOME/botd/asks/` and can only search the web. `--here` runs it in the project around the current directory and lets it read files there. The [`[ask]`](./configuration.md#ask) table sets the model, the tools (`web`, `read`, `edit`, `shell`), where it runs and the default mode.

| Option | Meaning |
| --- | --- |
| `--continue` | Continue the newest session `botd ask` started. |
| `-r`, `--resume <id>` | Continue any session, ask or not. |
| `--mode once` | Print the reply and exit. |
| `--mode continue` | Wait in the terminal for the next question. An empty line ends it. |
| `--here` | Ask in the project around the current directory, and let the agent read files there. |

In `--mode continue`, an approval shows the harness summary above the choices. For a native edit this can include the target path and lines to remove and add. The preview can be cut short. A file change line identifies the operation before its outcome is known. In `--mode once`, the CLI declines requests instead of waiting for input.

With no `--mode`, `[ask] mode` decides. Any launcher that can run a command and show its output can ask. With [fuzzel](https://codeberg.org/dnkl/fuzzel):

```sh
q=$(fuzzel --dmenu --prompt "ask: " < /dev/null) && notify-send "botd" "$(botd ask "$q")"
```

> **Partly built.** `tools` in a preset is honored by the Claude Code harness only. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) has the rest.

## `botd new`

```sh
botd new "tidy the README"
botd new --model work/vendor/model "explain the failing test"
botd new --project ~/notes --title "trip plan" < brief.md
```

Starts a plain [session](./concepts.md#sessions) on a project and prints its id. Open it in botui with `botui attach --session <id>`.

| Option | Meaning |
| --- | --- |
| `--project <dir>` | The project folder. The default is the Git repository around the current directory, or the directory itself. |
| `--title <text>` | The session's title. The default is the start of the prompt. |
| `--model <profile/model>` | Choose a registered profile and a model for this session only. Requires an operator. |

For example, `work/vendor/model` names the profile `work` and the model `vendor/model`. Use `botd status` to check profiles. The harness decides which model IDs it supports. A session ID confirms that botd recorded the session. Check the turn result to confirm execution.

Omitting `--model` uses the project's defaults. Selecting a different profile or model starts with no model options, so settings for the default model cannot reach a different provider. The project permission mode still applies. Use `botd sessions --inspect <id>` to see the recorded choice.

**From a bot's agent.** An agent in a bot's own thread can run it too, when the bot's `sessions` is `start` or `manage`, as `botd new [--project <folder>] <prompt>`. The prompt is then required. The project folder, which is the one `--project` names or the default above, must exist: botd resolves its links, refuses a `..` part and runs the session in the resolved folder. The session runs on the bot's profile and model with no wider a permission mode than the thread that ran the command, and starts with a first message that says which bot opened it. A bot has at most 3 sessions it opened open at once. `botd` prints the new session's id. With `start_session` in `ask_before` it prints that the session waits for your yes, and the decision shows the bot, the resolved project, the profile and model, the mode, the tools and the prompt. A worker thread and a bot whose `sessions` is `none` are refused, and the refusal names the key. See [`sessions`](./configuration.md#access).

## `botd sessions`

```sh
botd sessions                 # newest first, asks included
botd sessions --inspect <id>  # settings, adapter claims and current observations as JSON
botd sessions --asks          # only asks
botd sessions --grep rebase   # only sessions where it was said
```

Lists sessions, newest first. A bot's standing thread is not a session; `botd bots` lists the bots.

| Option | Meaning |
| --- | --- |
| `--asks` | Only sessions `botd ask` started. |
| `--project <dir>` | Only sessions in this project folder. |
| `--grep <text>` | Only sessions where this text was said, in a prompt or a reply, ignoring case. Searches the activity log. |
| `--archived` | Include archived sessions. |
| `--json` | Print JSON. |

Use `--inspect` with a session id or unique prefix, including an archived session. Leave off the list filters. The JSON has four parts.

- `recorded` shows the session's profile, selected model, permission mode and tool categories from the shell snapshot. A preset can request tools the harness does not enforce.
- `adapter.advertised` comes from the current profile in `describe_server`. For example, `compact` describes an adapter method. There is no `botd compact` command. If the profile disappeared or the request failed, read `adapter.unavailable`.
- `client.answer_approval` lists pending harness approval ids for this session and the operator command to answer them. Run `botd decide` to see the choices before answering. A read-only role or an empty queue gives an explanation instead. Questions with multiple answers and decisions raised by agents have their own formats in [the decision queue](#botd-decide).
- `effective.turn` identifies the active turn. Its [observation](./specs/wire/frames.md#turn-observations) separates built-in tools offered, decisions seen and provider features witnessed. A field with `Ok` contains the observed set. A field with `Err` explains what is missing. An empty offered set means no built-ins were offered.

For example, `["edit","asked"]` means the harness asked about an edit. Check the request with `botd decide` before choosing an option. Inspection reads the pending queue and the turn separately. You can see `asked` before a request appears or after someone answers it. Refresh the inspection and use only a pending request for that session. An operator can use `botd decide <request> <answer>` with an option from that request. An `allowed` decision tells you that the call passed the approval check. Check its result separately to see whether the file changed.

| Route | What a live inspection can confirm |
| --- | --- |
| botd | Built-in tool kinds after filtering, approval and refusal decisions, and observed provider features such as usage. |
| ACP | An agent asking for a recognized file or command approval. Its startup declarations and the option sent back do not prove what the agent executed. |
| pi | This adapter provides no turn observation. Its launch flags describe requested tools. |
| Claude Code | A recognized file or command approval from the CLI. A signed-out session may fail before any turn starts. |
| Codex | This build skips configured Codex profiles and gives the reason at daemon startup. |

Read `effective.unavailable` for an idle or unobserved session, a failed read or an older daemon. Inspection starts no turn and probes no provider. Discard the result when the turn ends or the connection closes. Use `botd status` to check registered local profiles and session counts.

**From a bot's agent.** Only a bot whose `sessions` is `manage` may run it, and it lists the newest 100 plain sessions that are not archived, with `--json` only. The options above that filter are for you. It prints each session's id whole, which `botd session` takes.

## `botd session`

```sh
botd session show 4f2a9c1e-7b3d-4e58-9a06-1c2d3e4f5a6b
botd session send 4f2a9c1e-7b3d-4e58-9a06-1c2d3e4f5a6b "Also check the Firefox build."
botd session stop 4f2a9c1e-7b3d-4e58-9a06-1c2d3e4f5a6b
```

For a bot's agent: read a plain session, send it a message and stop it. They are [`read_session`, `message_session` and `stop_session`](./specs/agent-tools.md#reaching-a-session). You have no use for them, since you can do all three in the terminal UI, and `botd session` refuses to run for you and says so. Open a session with `botui attach --session <id>`, or send a message and read the reply with `botd ask -r <id>`.

The session is named by its id, whole, as `botd sessions` prints it. A bot reaches a plain session the bot opened when its [`sessions`](./configuration.md#access) is `start` or `manage`, and any plain session when it is `manage`. A bot's standing thread, a worker thread and a thread that does not exist are refused alike. A worker thread may not run them. With `read_session`, `message_session` or `stop_session` in `ask_before`, the command prints that it waits for your yes and the decision's id, and the decision shows the bot, the session and, for a message, the text whole. A message into a session that is wider than the bot always waits, as above.

| Command | What it does |
| --- | --- |
| `botd session show <id>` | Prints the session's title, project, state and its latest messages, oldest first. `--limit <n>` says how many, from 1 to 50 and 20 by default. `--json` prints the answer of `read_session`. Only what was said is shown, not commands, file changes or tool calls. A text over 1,500 characters is cut. |
| `botd session send <id> <text>` | Queues a message in the session, framed with the name of the bot, so the agent in the session knows it is not you. The session reads it after the turn that runs and then starts a turn on it. It is never steered into the turn that runs, whatever `threads.follow_up` says. Give `-`, or no words with input that is not a terminal, to read the text from standard input. The session must not be archived. When the session runs in a wider permission mode than the bot, or with a kind of tool the bot lacks, the message waits for your yes whatever `ask_before` says, and the decision names the session's mode and tools. |
| `botd session stop <id>` | Stops the session's work: it interrupts the turn that runs, cancels the turns that wait, drops messages that wait for a turn and withdraws the decisions the session has open. The session stays, idle, and starts again when a message reaches it. It prints `stopped`, or `nothing to stop` when nothing ran, waited or was open. |


## `botd run`

```sh
botd run "Add a --json flag to botd bots."            # chief, in the folder you are in
botd run --bot writer --project notes "Draft the release post."
botd run --wait "Why does the build fail on main?"   # stay until it is over
echo "Rename the old API." | botd run -
```

Hands a bot work. The bot files it as a [task](./concepts.md#tasks-and-threads) and starts threads for it. `botd run` prints the task's id, says on standard error which bot took it, and returns; the work goes on in the daemon. A busy bot takes the task when its turn ends.

| Option | Meaning |
| --- | --- |
| `--bot <name>` | The bot to hand the work to. The default is the bot `[bots] default` names. |
| `--project <name or path>` | Where the work happens: a project's title, or a folder on the daemon's machine. A value with a `/` in it, or that starts with `.` or `~`, is a path. The default is the folder you ran `botd` in. |
| `--title <text>` | A line to show for the task. The default is the prompt's first line. |
| `--after <task>` | The task waits to start until that task is done. Give it more than once to wait on several. |
| `--finish-after <task>` | The task may start now, but is not done until that task is. Use it for work that stacks, such as a pull request on top of another. |
| `--wait` | Stay attached, print each status line and each decision the task waits on, then the summary. Exits 0 when the task is done, and 1 when it failed or was cancelled, with the reason on standard error. |

## `botd capture`

```sh
botd capture "the export button does nothing on Safari"
botd capture --bot writer --project notes "the intro needs a story, not a list"
```

Hands a bot a thought that is not yet work, and returns as soon as the daemon has stored it. The bot reads it in order with everything else and files it as a **note** on an open task, a **subtask** of one, or a **task** of its own, and the capture records where it went. Until the bot files it, it stays among the bot's unfiled captures, and a restart does not lose it. A capture the bot read and left unfiled shows in `botd decide` until it is filed.

| Option | Meaning |
| --- | --- |
| `--bot <name>` | As for `botd run`. |
| `--project <name or path>` | Where a task made from the thought runs. A thought names no project unless you give one. |
| `--command-id <uuid>` | Store the thought under this id. Sent again under the same id, it is stored once. When `botd` cannot tell whether the daemon stored it, it prints the id so you can try again with it. |

## `botd tasks`

```sh
botd tasks          # open tasks as a tree
botd tasks --all    # finished tasks too
```

Lists tasks, oldest first, one a line: the start of its id, its phase, its bot, its title and, for an open task, the bot's latest status line. Subtasks are indented under their parent, and a task waiting on you is marked.

| Option | Meaning |
| --- | --- |
| `--all` | Show finished tasks too. |
| `--bot <name>` | Show only this bot's tasks. |
| `--json` | Print JSON. |

## `botd task`

```sh
botd task 0193b0a1
botd task 0193b0a1 --cancel
botd task 0193b0a2 --after 0193b0a1          # starts once 0193b0a1 is done
botd task 0193b0a2 --finish-after 0193b0a1   # works now, finishes after it
botd task 0193b0a2 --not-after 0193b0a1
```

Shows one task in full: its brief, journal, notes, outcome, subtasks, and its threads, each under the thread that started it. `--cancel` cancels the task and the subtasks under it: their worker threads stop, and their open decisions are withdrawn. It also shows what the task waits on, the tasks it comes after, and the open tasks that come after it. `--after` and `--finish-after` link the task to come after another of the same bot's tasks, and `--not-after` drops the link. [Task order](./concepts.md#task-order) says what each link holds back. `--json` prints JSON. The data comes from the [wire protocol](./specs/wire/frames.md#tasks), so a front end of your own can show the same.

## `botd decide`

```sh
botd decide                       # everything waiting on you
botd decide 0193b0a2 "ship it"    # answer one, with an option or your own words
botd decide 0193b0a2 -a scope=small -a deadline=friday
```

Lists the decisions waiting on you, oldest first, or answers one. Each harness approval occupies one line. Paths, proposed text and option ids keep their case. Use the request id at the start of that line to answer. The queue holds a bot's or worker's questions (`raise_decision`), a harness's approvals and questions in any thread, the approvals of steps a bot's `ask_before` list holds, and items that need an action rather than an answer: a memory server that cannot be reached or refuses a bot's credentials, or a capture read and not filed. Those leave by themselves when the cause is gone. One stays until you dismiss it, because its cause is over by itself: it says a chain of bots passed `max_hops`, and `botd decide <id> ok` clears it.

A bot's `ask_before` list can hold a step, such as messaging a bot, handing off a task or writing a new bot, until you say yes. The queue shows it as an approval of that step: what the step would do, whole, and the options `approve` and `deny`. A question an agent raised itself, even with those two options, shows as a question from the bot, since answering it does nothing but tell the agent. `botd decide <id> approve` lets it happen, with access checked again, and `deny` or any words of yours refuse it. The bot is told what came of it either way. Nothing happens before you answer, and an approval for a task that ends is withdrawn. See [Bots working together](./concepts.md#bots-working-together).

The agent that asked is not held up. Your answer reaches it later as a message in its thread, even after its turn ended or the daemon restarted. `botd decide` refuses to run inside a harness session, so an agent cannot answer for you.

| Option | Meaning |
| --- | --- |
| `<id> <answer>` | The decision, and an option's id or label, or free text. |
| `-a`, `--answer <question=answer>` | For a request with several questions. Repeatable. |
| `--command-id <uuid>` | As for `botd capture`. A second try after an answer got through says it is answered already. |

## `botd memory`

```sh
botd memory list scout                 # newest first
botd memory search scout seed list     # best match first
botd memory show scout 01938a6e
botd memory edit scout 01938a6e        # opens it in $EDITOR
botd memory pin scout 01938a6e         # it stands in every priming
botd memory export scout ./scout-memory
```

Sees and fixes what a bot remembers, through the memory server that [`memory.server`](./configuration.md#memory) names, [memd](https://github.com/odonckers/memd) by default. A call the server does not offer is reported, not faked. Add `--person` to any of them to work on your own mind, which every bot reads.

| Command | What it does |
| --- | --- |
| `list <bot>` | Memories, newest first. `--kind` (episode, fact, intent, trait), `--pinned`, `--limit`. |
| `search <bot> <words>` | Memories that match, best first. |
| `show <bot> <id>` | One memory. |
| `edit <bot> <id>` | Opens its text in `$EDITOR`, and saves it if it changed. |
| `pin <bot> <id>`, `unpin <bot> <id>` | Make a memory stand in every priming, or let it go. |
| `forget <bot> <id>` | Forget a memory. |
| `export <bot> <dir>`, `import <bot> <dir>` | Write the mind to a folder as Markdown files, or add one. An imported file whose id the mind holds replaces that memory. |
| `login <bot>` | Store the bot's token for a server reached over TCP, read from standard input, in `$XDG_DATA_HOME/botd/client/memory-tokens.toml`. Tokens never go in `config.toml`. |
| `check [<server>]` | Check a memory server against the memory protocol and Priming. See below. |

An export or import travels in one message of the [wire protocol](./specs/wire/framing.md), at most 16 MiB; with botd-mem, `botd-mem backup` copies its folders for anything larger. The server gets two minutes for an export or import, and ten seconds for any other call. This build reaches a server over TCP only with `http://` on a loopback address.

### `botd memory check`

```sh
botd memory check                          # the server memory.server names
botd memory check /run/user/1000/mymemory.sock
botd memory check http://127.0.0.1:4673 --json
```

Checks a memory server against the [memory protocol](./specs/memory.md) and the promises of [Priming](./specs/priming.md) a client can see from outside. It talks to the server itself, not through botd. It sends every call the server lists, with good input and bad, and prints each rule on one line: `pass`, `FAIL` or `skip`, and why. It exits 0 when no rule fails and 1 when one does. `--json` prints the report as one line of JSON for scripts.

| Rule | What it holds the server to |
| --- | --- |
| `capabilities` | `GET /v1/capabilities` names protocol `0.1`, Priming `0.6-draft`, the server, and only known calls, each once. |
| `prime-and-remember` | Capabilities list `prime` and `remember`. `remember` answers `201` with an id, and `prime` answers `200`. |
| `answer-schema` | A priming has every field [`answer.schema.json`](./specs/priming/answer.schema.json) requires, and each `ref` is the start of its id and names one memory. |
| `memory-block` | Each layer's text is its items rendered by [the memory block](./specs/priming.md#the-memory-block) rules, byte for byte, and each item's `tokens` is right. |
| `budget` | Each layer's items fit the budget sent. With every budget 0, each layer is empty and `left_out` counts the memory that filled it. |
| `hashes` | `standing.hash` and `context_hash` are the SHA-256 Priming names. The current standing hash, sent with another event, gives `{hash, unchanged: true}` alone, and a stale one gives the text again. |
| `decision-id` | Every priming has a decision id of its own. |
| `remembered-is-found` | A remembered episode comes back in a priming whose event repeats its words, or in `list` where the server offers it. |
| `agent-required` | On a socket, a call with no `Memory-Agent`, or a name that breaks the rule, gets `400`. Over TCP, no token or an unknown one gets `401`. |
| `person-refused` | `prime` and `remember` as the person get `403`. Skipped over TCP, where the person signs in with a token of their own. |
| `bad-body` | A body that is not JSON, an empty event, a budget over 20,000, an unknown kind or source type, and a `null` in a payload each get `400` with the protocol's error body. |
| `listed-calls` | Each curation call the server lists answers good input, and refuses bad input: `404` for an unknown id, `400` for a bad query or body. Skipped when it lists none. |
| `unlisted-calls` | Each curation call the server leaves out answers `501` with `unsupported`. Skipped when it lists them all. |

The check acts as its own agent, `botd-check`, and never as one of your bots or as you. It writes a few memories in that agent's mind and forgets them at the end when the server offers `forget`. When it cannot, it says so and lists the ids it left. A server reached over TCP needs a token for `botd-check`, stored with `botd memory login botd-check`. It does not check the promises that need a second channel, such as a memory never reaching a channel whose readers may not see it.

## `botd log`

```sh
botd log                                         # the newest 100 steps
botd log --kind 'tool.*' --since 2h --grep cargo
botd log --spans                                 # one line a span, with how long it ran
botd log -f                                      # follow new steps
```

Reads the activity log: every step botd took, a prompt sent, a reply received, a tool call, a wait for the model, a decision, a memory call, a command refused, with the domain events beside them. It prints the newest steps, oldest first, one a line:

```
e00e4b4b  2026-12-18 00:45:44.589    prompt.sent               68701036           say hello again
3d017218  2026-12-18 00:45:44.589  > model.wait                68701036           waiting for the model
8c8c3898  2026-12-18 00:45:44.590  < model.wait                68701036           the wait ended: item
```

The columns are the end of the step's id, its time in UTC, a mark (`>` starts a span, `<` ends one), its kind, whose it is (the bot, then the end of the thread's id), and a summary of at most 120 characters. When more steps match, the next page's cursor prints on standard error; pass it to `--after` with the same `--order`.

Every filter you give must hold. A time is a duration ago (`30s`, `15m`, `2h`, `7d`, `1w`), a date (midnight UTC) or an RFC 3339 instant.

| Option | Meaning |
| --- | --- |
| `--bot <name or id>` | This bot's steps. Events have no bot: use `--thread` with its standing thread. |
| `--session <id>` | This session's steps. A session's id is its thread's. |
| `--thread <id>` | This thread's steps, by its full id. |
| `--task <id>` | This task's steps. |
| `--from <address>` | Steps and events whose author is this address, as `owen@home-mac` or `chief@home-mac`. See [Who wrote a step](#who-wrote-a-step). A row written before origins has no author, and `--from` never matches it. |
| `--kind <pattern>` | This kind, where `*` matches any run of characters. Repeatable. |
| `--since <when>`, `--until <when>` | Steps from or up to this time. |
| `--grep <text>` | Steps whose summary or body holds the text, ignoring case. |
| `--spans` | One line a span in place of its two rows, with how long it ran, or `open`. |
| `--open` | The spans that have not ended. |
| `--order asc`, `--order desc` | Oldest first from the oldest, or newest first from the newest. |
| `--limit <n>` | At most `n`, 1 to 1000. The default is 100. |
| `--after <cursor>` | The page after a cursor. |
| `--json` | One JSON object a line, with the fields the [wire protocol](./specs/wire/frames.md#reading-the-activity-log) names. |
| `-f`, `--follow` | Print the last steps, then each new one as it is written, checking once a second. Takes the filters, but not `--since`, `--until`, `--after`, `--order`, `--spans` or `--open`. |

The kinds:

| Kind | Records |
| --- | --- |
| `prompt.sent`, `reply.received` | A prompt reached the harness, with the message, model and permission mode; a reply settled. |
| `model.wait`, `tool.call`, `turn` | Spans: a wait for the model, one tool call, one turn. |
| `decision.raised`, `decision.answered`, `decision.withdrawn`, `decision.expired` | A span for a request that waits on you: raised, then answered, withdrawn by the harness, or expired with its turn. |
| `session.started`, `session.stopped` | botd opened or closed a harness session. |
| `memory.prime`, `memory.remember`, `memory.curate` | A call to the memory server. |
| `bot.soul_refused`, `bot.remember_dropped` | A turn ran with no soul, or was never recorded in memory. The summary says why. |
| `bot.access_refused` | An agent acting for a bot tried to reach another bot, to write one, or to change a setting, a bot file or a soul with `botd`, and its `[access]` table did not allow it, or a chain of bots passed `max_hops`. The summary says which key would allow it. |
| `config.changed` | A setting, a bot file, a preset or a soul was changed, by you or by an agent of a bot with `botd config set`, `botd config unset` or `botd soul edit`. The body holds the file, the key and the diff, and the step is by whoever made the change. A secret's value is never in the diff. |
| `command.refused` | A command the server did not accept, and why. |
| `notify.sent`, `notify.failed` | A notification went to a front end in use, a registered notifier or a configured notifier, or a notifier failed or none took it. The body holds the notification and where it went. |
| `log.pruned`, `log.dropped` | A prune, or steps dropped while the database was away. |
| `event.<type>` | A domain event, such as `event.turn_settled`. |

### Who wrote a step

Every step and every event has an `origin`, which botd fills in and nothing a client or an agent sends can change. It holds the `author`, an address of the form `name@daemon`; `via`, how the row came in; and `on_behalf_of`, the people and bots the author acts for, a person first. The [wire protocol](./specs/wire/frames.md#origins) defines the three.

```sh
botd log --from owen@home-mac --kind 'event.*'
botd log --from chief@home-mac
```

The first prints what you typed. The second prints what the bot `chief` wrote or did, as an agent in its threads, with a tool call, or when another bot's message reached it. `botd log show` prints a row's `origin` with the rest of its fields. In SQL the author is `origin->>'author'` and the chain is `origin->'on_behalf_of'`:

```sh
botd log sql "select origin->>'author' as author, count(*) from activity group by 1 order by 2 desc"
```

A daemon's name is [`[server] name`](./configuration.md#server), and its default is the machine's host name. Either is tidied into a name an address can hold: lowercased, any character other than a letter, digit or `-` made `-`, `-` trimmed from the ends, and at most 64 characters kept, so a name that is not tidy still starts the server. A person's name is the name of the account that runs botd. A bot's is its file's name, and no bot is named `botd` or for you. The agent of a session, which has no bot, is written as `botd@<daemon>`, acting for you. Rows written before this version have no author: a step has only `{"via":"user"}`, `{"via":"daemon"}` or `{"via":"harness"}`, and an event has `{}`. `--from` is answered from an index on the author, over events and steps alike, and is quick on a large log. The device of an origin is `local` for every front end on the server's own socket, and names the paired device for one that came in over TCP.

**Who reads what.** You read everything. An agent that runs `botd log` from its shell reads only its own session's steps and events; botd tells which session by the harness process the connection comes from, and refuses with `forbidden` when it cannot tell. The agent of a bot's standing thread reads that thread's steps and events, as any session's agent does. If the bot's `oversee` key names bots, the agent reads as the bot instead: the steps of the bot, all its threads included, and of every bot it oversees, and no events, which name a thread and no bot. A bot that oversees a bot that oversees a third does not read the third, and a worker thread's agent reads its own thread only. The access is read at the time of the request, so an edit to `oversee` applies to the next `botd log`. PostgreSQL enforces this with a role per session, and one for each bot, that sees only its rows, in a read-only transaction stopped after 10 seconds. An agent cannot prune. botd needs a database user that can create roles; for your own server, grant `CREATEROLE` to the user in [`store.database`](./configuration.md#store).

**Limits.** A statement runs at most 10 seconds. An answer holds at most 8 MiB. Agents' questions take turns, eight at once, and never hold up yours.

> **Partly built.** `--task` matches nothing until tasks record their steps. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) has the rest.

### `botd log show`

```sh
botd log show e00e4b4b
```

Prints one step, or one span by its start id, with every field and its body as JSON. Give the end of the id from the listing, eight hex digits at least. A body too large for its row is kept in a file under `$XDG_DATA_HOME/botd/attachments/`, and `show` reads it back.

### `botd log sql`

```sh
botd log sql "select kind, count(*) as n from activity group by kind order by n desc"
```

Runs one read-only `select`, `with`, `values` or `table` statement and prints a tab-separated table. A statement that tries to write, change its role or run a second statement fails and does nothing. `--limit` sets the most rows, 1 to 1000, the default; `--json` prints `columns`, `rows` and `truncated`.

| Relation | Holds |
| --- | --- |
| `activity` | Every step and event: `id`, `at`, `bot`, `session`, `thread`, `task`, `turn`, `kind`, `phase`, `span`, `origin`, `summary`, `body`, `body_attachment`, `written`. |
| `spans` | One row a span: `span`, `kind`, `bot`, `session`, `thread`, `task`, `turn`, `origin`, `summary`, `started`, `ended`, `duration`, `open`, `start_id`, `end_id`, `start_body`, `end_body`, `start_attachment`, `end_attachment`. |
| `steps`, `events` | The tables behind `activity`. |

`bot` is a bot's id, not its name. `body` is `jsonb`, so a query can reach into it with `body->'message'->>'text'`.

### `botd log prune`

```sh
botd log prune --before 90d
```

Deletes the steps recorded before a time, and the body files no remaining step or event uses. It never deletes an event, only you can run it, and nothing is pruned unless you do. botd records it as a `log.pruned` step. A file that could not be removed stays queued, and the next prune removes it.

## `botd backup`

```sh
botd backup [<folder>]
```

Copies the database and its attachments into a new folder, `$XDG_DATA_HOME/botd/backups/botd-<time>/` or the folder you name, which must not exist yet. See [Back up and restore](./backup.md).

## `botd restore`

```sh
botd restore <folder>
```

Loads a backup into an empty database, with the server stopped. See [Back up and restore](./backup.md).

## `botd project`

```sh
botd project trust            # the project around the current directory
botd project trust ~/src/app
botd project untrust
```

Trusts a project, or takes trust back. Until you trust it, a session runs Claude Code with only your own settings in `~/.claude`, so a cloned repository cannot run code as you before you have read it. botd passes `--setting-sources user`, and Claude Code skips what the project supplies: `.claude/settings.json` and `settings.local.json` with their hooks, `env` and helpers; the MCP servers in `.mcp.json`; `CLAUDE.md`, `CLAUDE.local.md` and `.claude/rules`; and the project's skills, commands and subagents.

Every project starts untrusted. The project must already exist on the server, so start a session in it first. A change applies from each session's next turn.

> **Not built yet.** botd does not ask you in the decision queue when an untrusted project has its own settings.

## `botd paths`

```sh
botd paths
botd paths --json
```

Prints where botd keeps its files on this machine: the five base directories (`config`, `data`, `state`, `cache` and `runtime`), and then each file or folder of the [directory layout](./configuration.md#directory-layout) by name: `config_file`, `bots`, `presets`, `database`, `attachments`, `logs`, `socket`, `memory_socket` for botd-mem's socket, and the rest. Each line has a name and an absolute path, and says when nothing is there yet. When `store.database` is a URL of your own, the `database` line shows that URL and says it is your own server, in place of a folder botd would manage, and its JSON entry has a `url` in place of `path` and `exists`. The paths come from the `XDG_*` variables and `$HOME` of the command, the same way the daemon works them out, so run it as the user the daemon runs as. It reads the configuration for that one key, `store.database`, and still prints every path when the configuration does not load. It needs no running daemon.

| Option | Meaning |
| --- | --- |
| `--json` | Print `{"directories":{…},"paths":[{"name":…,"path":…,"exists":…}]}`. |

## `botd config`

```sh
botd config get threads.default_model   # the value, and the layer it came from
botd config set schedule.missed skip
botd config check                       # validate everything
botd config path                        # all five botd directories
```

Reads, changes and checks configuration. [Configuration](./configuration.md#the-botd-config-command) lists every key.

`set` and `unset` print the change as a diff, or say that the file already said so. When a server runs, they go to it: it checks a change from a bot's agent against that bot's [`[access]`](./configuration.md#access), and a change from you against nothing, and it records each as a `config.changed` step in [`botd log`](#botd-log). With no server running, only you can be asking, and the files are changed directly. A change that waits for your yes prints `waiting` and the decision's id, and is answered with [`botd decide`](#botd-decide). An agent that botd runs for a bot is told apart from you by the process its command runs in, and its steps are authored by the bot, with `tool` as the way they came.

| Command | What it does |
| --- | --- |
| `path [kind]` | Print a botd directory (`config`, `data`, `state`, `cache`, `runtime`), or all five. |
| `get <key>` | Print a key's effective value and the layer it came from. |
| `set [--bot <name> \| --preset <name>] <key> <value>` | Validate a value, then write it in place: to `config.toml`, or to a bot's file or a preset. |
| `unset [--bot <name> \| --preset <name>] <key>` | Remove a key, so its default applies. |
| `check [file]` | Validate the configuration, or one config, bot, preset or `.botd.toml` file. |
| `schema` | Print the schema: `--format json` (for editor completion) or `markdown`, and `--file config`, `project`, `bot` or `preset`. |

## `botd soul`

```sh
botd soul show writer
echo "# writer\nPlain and dry." | botd soul edit writer
botd soul edit writer          # opens $EDITOR on a terminal
```

Reads and writes a bot's [soul](./souls.md). `show <bot>` prints it. `edit <bot>` reads the new text from standard input when it is not a terminal and opens `$EDITOR` when it is. The change is checked and recorded like any [`botd config`](#botd-config) change, and what happens to it follows the `soul` key of the bot whose soul it is: `ask` waits for your yes in the decision queue, `tell` writes it at once, and `locked` refuses an agent. You are never held to those.

## `botd pair`

```sh
botd pair                                         # on the server
botd pair --address nas.tailnet.ts.net:7443 --label "owen's phone"
botd pair --role observer
```

Makes a one-time code that lets one device connect to the daemon over TCP, and prints it as a QR code, as a `botd-pair://` URI and as the `botd host add` command to run on the other machine. The daemon must listen on TCP first: set [`[server] listen`](./configuration.md#server) and restart it, or `botd pair` says it is not listening.

- **The code.** It works once, for five minutes, and lives only in the daemon's memory, so a restart voids it. Ten wrong tries void every open code.
- **The address.** `--address` is the `host:port` the device dials, such as the server's tailnet name. Without it, the code names the first address the daemon listens on, with this machine's host name in place of `0.0.0.0`.
- **The role.** `--role operator` lets the device do everything you can; `--role observer` lets it read and change nothing. Use [guest pairing](./server.md#sharing-a-contact-directory) for a restricted directory. The default is [`[server] default_device_role`](./configuration.md#server).
- **The device's name.** `--label` names it. Without it the device proposes its own, such as its host name.

`--json` prints the code, the URI, the certificate's fingerprint and when the code expires, with no QR code.

## `botd host`

```sh
botd host add nas 'botd-pair://nas.tailnet.ts.net:7443?code=…&fp=…'
botd host add nas --ssh nas
```

`botd host add <name> <uri>` pairs this machine with a daemon from the URI `botd pair` printed there, and adds a `tcp` route to [`[hosts.<name>]`](./configuration.md#hostsname). It checks that the daemon's certificate matches the fingerprint in the URI before it sends anything, and that the daemon knew the code, so a machine in the middle learns nothing it can use. Then `botd --host <name>` reaches that daemon over TLS.

`--ssh <host>` adds a [bridge](#botd-bridge) route, `ssh <host> botd bridge`, instead of pairing. `--device` sets what the daemon calls this machine; it defaults to the host name.

The token and the pinned certificate go into `~/.local/share/botd/client/credentials.toml`, readable by you only, never into `config.toml`. If the daemon's certificate changes, `botd` refuses to connect and says so: pair again with a new code. If the daemon revoked the device, `botd` says to pair again.

## `botd devices`

```sh
botd devices
botd devices revoke owens-phone
```

Lists the devices paired with the daemon: each one's name, role, when it paired, when it was last seen and how many connections it has open. `revoke <device>` forgets a device and closes its connections at once. It must pair again with a new code.

What a paired operator device sends is written as yours, with the device's name in its origin, so `botd log show` says which device sent it. An observer device sends nothing that is written. Run `botd log` on the server through its local socket. Paired devices cannot query or prune the activity log.

See [single-use proposals](./server.md#requesting-one-task-proposal) for the separate grant, submission, review and revocation commands. See [reviewed text answers](./server.md#reviewing-a-text-answer) for owner-run inference and separate disclosure.

## Set up a phone or laptop over Tailscale

Tailscale gives each machine a stable address that only your devices can reach. On the server:

```toml
# ~/.config/botd/config.toml
[server]
listen = ["100.64.0.12:7443"]   # the server's tailnet address: tailscale ip -4
```

Listening on the tailnet address keeps the port off your LAN. `0.0.0.0:7443` listens on every interface; then let only your tailnet through, with your firewall or Tailscale's access rules. Restart the daemon with `botd service restart`, then:

```sh
botd pair --address nas.tailnet.ts.net:7443
```

On the laptop, run the `botd host add` command it printed. A phone app scans the QR code. Pairing pins the daemon's certificate, so the connection is safe even if the tailnet is not.

## `botd bridge`

```sh
ssh nas botd bridge
```

Copies its standard input and output to the daemon on its own machine, starting it first when none runs and the `local` host's `autostart` allows. You rarely run it yourself: a host's bridge route runs it on the other machine, over SSH or Tailscale SSH, and `bot` on this machine talks to that daemon through it.

```toml
[hosts.nas]
routes = [{ kind = "bridge", command = ["ssh", "nas", "botd", "bridge"] }]
```

Then `botui --host nas` opens the TUI on the daemon on `nas`, and the commands that talk to a daemon take `--host nas` too. A folder on this machine means nothing to `nas`, so name a project by its full path there: `botd --host nas new --project /srv/site`.

- **No prompts.** The bridge runs outside the terminal's foreground, so it cannot ask for a password or a passphrase. Use a key in your SSH agent, or Tailscale SSH. A bridge that fails shows what its command printed.
- **Who you are there.** The bridge reads no frames. The daemon on `nas` sees an operator on its own socket, since SSH already checked who you are. That holds for anything that can run `ssh nas`, an agent on this machine included, so give agents no SSH key you would not let them use.

## `botd help`

```sh
botd help --agent
botd help config set
```

`botd help <command>` prints that command's help. `botd help --agent` prints the whole command reference an agent reads: a preface on how access works, then a section for every command and subcommand, made from the commands themselves, so it names every command `botd` has and cannot go stale. The built-in botd skill points each agent botd runs at it.

## `botd serve`

```sh
botd serve             # run the daemon in the foreground
botd service install   # a systemd user unit on Linux, a launchd agent on macOS
botd service restart   # after an upgrade, or a change to a setting read at start
botd status            # is botd installed and running, where are its socket and data, and does the memory server answer
```

`botd serve` runs the daemon in the foreground, and `botd` with no command prints this page's commands and runs nothing. `botd service install` registers the daemon as a user service, running `botd serve`, and runs `botd-mem service install` too unless `memory.server` names another server, then prints how to start them. It stops with an error when botd-mem is not on `PATH`. `botd service restart` restarts the installed services, botd-mem's included, so they run the version now installed and take settings that apply only at start, such as `[providers]` and `[profiles]`. Without a service, every command that needs a daemon starts `botd serve` in the background when none is running, and `botd-mem serve` from `PATH` with it when `memory.server` is `botd-mem`, botd-mem has no user service and none answers. `serve`, `service` and `status` work on this machine only and refuse `--host`.
