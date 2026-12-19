import ael
import ael.ref

# ---------------------------------------------------------------------------
# Harnesses: the adapter interface (R4 plugin boundary), botd's own agent
# loop on an inference provider (the primary harness), and the adapters that
# wrap agent CLIs: Claude Code, Codex, ACP agents and pi (R3 child-process
# protocols).
# ---------------------------------------------------------------------------

ael.Interface("harness_adapter") {
    title = "Harness adapter interface"
    statement = "Two Rust traits. A driver represents one configured profile (one account): it reports health, sign-in state, models and capabilities, and opens sessions. A session represents one native process or connection: it hosts one or more native threads, accepts turn, steer, interrupt, answer, rollback, fork and compact calls, and emits one stream of normalized events whose end means the process died."
    mechanism = "plugin"
    compatibility = "In-tree only. Adapters are compiled with the workspace, so the traits may change together with every adapter in one commit. An operation a harness lacks is reported in its capabilities and returns a typed unsupported error."
    delivery = "Events for one native thread are delivered in the order the harness produced them."
    preserves = [ref.invariant("capabilities_are_honest"), ref.invariant("every_turn_settles")]
}

ael.Invariant("capabilities_are_honest") {
    title = "Capabilities are honest"
    statement = "An adapter declares a capability only when the harness really has it. It never emulates a missing permission mode, plan mode, rollback or steering by other means, and it passes the harness's own approval options through unchanged."
    rationale = "The engine and the client decide what to offer from capabilities alone. An emulated capability behaves differently from the real one in ways the user cannot see."
    category = "consistency"
    scope = [ref.component("harness_api"), ref.component("harness_claude"), ref.component("harness_codex"), ref.component("harness_acp"), ref.component("harness_pi"), ref.component("harness_bitloop")]
}

ael.Invariant("instances_are_isolated") {
    title = "Profiles are isolated"
    statement = "Two configured profiles of one harness share no session, credential, model catalog or environment. An adapter passes its child process only the environment the profile configured, with inherited variables that would leak a parent agent session removed. No adapter puts a credential or a botd token on a command line, where other local users can read it."
    rationale = "A user with a work account and a personal account must never have a turn run under the wrong one. botd itself often runs inside an agent's shell, whose variables would make a child CLI think it is nested."
    category = "security"
    scope = [ref.component("harness_api"), ref.component("harness_claude"), ref.component("harness_codex"), ref.component("harness_acp"), ref.component("harness_pi"), ref.component("harness_bitloop")]
}

ael.Invariant("profile_sessions_are_capped") {
    title = "Each profile runs a bounded number of sessions"
    statement = "A profile runs at most `profiles.<profile>.max_sessions` sessions at once, 5 unless the user sets it. A turn that needs a session while its profile is at the cap first closes the profile's longest-idle session; when none is idle, the turn waits, shown as waiting for a session, until one closes. `botd status` shows each profile's running sessions and its cap."
    rationale = "A plan's limits assume ordinary, individual use. An always-on daemon with bots, workers and routines can pass that without the user noticing, and a cap keeps it visible and in the user's hands."
    category = "budget"
    scope = [ref.component("engine"), ref.component("config"), ref.component("harness_api")]
}

ael.Invariant("child_processes_are_owned") {
    title = "Child processes are owned"
    statement = "Every harness process runs in its own process group and is recorded in an on-disk ledger with its process id, group id, start time and the server instance that started it. Its group is terminated when its session closes or the server exits cleanly. An entry is durable before the harness program executes, and its start time is recorded independent of time zone and locale. After a server that was killed, the next boot terminates, before any turn is recovered, every ledger entry whose leader still runs with the recorded start time, or whose leader is gone while its group still has members. An entry whose process id now names a process with another start time is removed without signalling it. A helper that leaves the process group is not covered. A harness process also exits when its standard input closes."
    rationale = "Agent CLIs start detached helpers. Orphans keep editing files and holding a native thread's writer lock after botd believes the session is over. A killed server runs no cleanup, so the guarantee after a kill is at next boot, and the ledger makes that exact instead of a search by name."
    category = "safety"
    scope = [ref.component("harness_api")]
}

ael.Constraint("account_terms") {
    title = "Harness accounts keep their terms"
    statement = "botd drives a harness's plan login only through that harness's unmodified CLI, signed in by the one person who runs the server. An API key the user configured may be used by botd directly, sent only to the provider's `base_url`."
    description = "A plan login (Claude Free, Pro, Max or Ultra, a ChatGPT plan for Codex, or a Mistral plan signed in through Vibe, or any plan a pi profile signs in to) serves only the person who signed in. A paired device is that person's own device, never another person's. Other people attach to their own server or to a profile configured with their own API key. A daemon with more than one member runs on an API key or a cloud account its owners hold, never on a plan login. Sign-in happens only through the CLI's own flow, which the user runs; botd never offers a sign-in, and never asks for, reads, copies, stores, logs or forwards an account's session or OAuth token. The configuration reference describes API keys and cloud credentials for a profile, not plan tokens. The adapter runs the CLI as its vendor ships it and keeps the CLI's own system prompt and client identity. A pi profile signs in through pi's own flow, and botd cannot see which login pi holds, so the docs tell the user that the plan's terms decide whether a third-party agent may use it. The API adapter never uses a plan login: it takes only an API key from its provider's key file, never logs it, never puts it on a command line or in a command's environment, and sends it only to the provider's `base_url`."
    rationale = "Anthropic's terms let a person drive their own signed-in, unmodified Claude Code from scripts, but bar routing plan credentials on behalf of other users, handling plan tokens, and sharing a login. Advertised plan limits assume ordinary, individual use. Breaking these terms can get the user's account suspended without notice."
    category = "policy"
    scope = [ref.component("harness_api"), ref.component("harness_claude"), ref.component("harness_codex"), ref.component("harness_acp"), ref.component("harness_pi"), ref.component("server"), ref.component("config")]
}

ael.State(ref.component("harness_api"), "session") {
    title = "Harness session lifecycle"
    statement = "The lifecycle of one native process or connection, as reported on the session record. The starting sub-phase shown to users is set only from protocol signals, never from timers."
    form = "model"
    persistence = "memory"
    access = "owner_only"
    concurrency = "single_owner"
    phases = ["starting", "ready", "running", "waiting", "stopped", "error"]
    transitions = [
        ael.Transition {
            from = "starting"
            to = "ready"
            via = [ref.component("harness_api").operation("drive_session")]
            condition = "The harness completed its handshake."
        }
        ael.Transition {
            from = "ready"
            to = "running"
            via = [ref.component("harness_api").operation("drive_session")]
            condition = "The harness confirmed a turn started."
        }
        ael.Transition {
            from = "running"
            to = "waiting"
            via = [ref.component("harness_api").operation("drive_session")]
            condition = "The harness is blocked on an approval or a question."
        }
        ael.Transition {
            from = "waiting"
            to = "running"
            via = [ref.component("harness_api").operation("drive_session")]
        }
        ael.Transition {
            from = "running"
            to = "ready"
            via = [ref.component("harness_api").operation("drive_session")]
            condition = "The turn reached a terminal status and the native thread is reusable."
        }
        ael.Transition {
            from = "starting"
            to = "error"
            via = [ref.component("harness_api").operation("drive_session")]
            condition = "The process failed to start, the handshake failed, or the CLI version is unsupported."
        }
        ael.Transition {
            from = "running"
            to = "error"
            via = [ref.component("harness_api").operation("drive_session")]
            condition = "The process exited or the protocol broke."
        }
        ael.Transition {
            from = "waiting"
            to = "error"
            via = [ref.component("harness_api").operation("drive_session")]
            condition = "The process exited or the protocol broke while a request was open."
        }
        ael.Transition {
            from = "ready"
            to = "stopped"
            via = [ref.component("harness_api").operation("drive_session")]
            condition = "The session was closed or its idle deadline passed with no background work pending."
        }
        ael.Transition {
            from = "starting"
            to = "stopped"
            via = [ref.component("harness_api").operation("drive_session")]
            condition = "The session was closed before it became ready."
        }
        ael.Transition {
            from = "running"
            to = "stopped"
            via = [ref.component("harness_api").operation("drive_session")]
            condition = "The session was forced closed, for example after an interrupt timed out."
        }
        ael.Transition {
            from = "waiting"
            to = "stopped"
            via = [ref.component("harness_api").operation("drive_session")]
            condition = "The session was forced closed."
        }
    ]
}

ael.Operation(ref.component("harness_api"), "probe") {
    title = "Probe a profile"
    statement = "Reports whether the CLI is installed, its version, sign-in state, models with their option descriptors, and capabilities."
    interface = ref.interface("harness_adapter")
    effects = ["io"]
    post = [
        "The probe is passive: it starts no user MCP server, runs no hook, opens no persisted session and triggers no sign-in."
        "A missing or unsupported CLI is a reported status, not an error."
    ]
    preserves = [ref.invariant("instances_are_isolated")]
}

ael.Operation(ref.component("harness_api"), "drive_session") {
    title = "Open and drive a session"
    statement = "The session calls: open, ensure a native thread (new, load or resume), start a turn, steer, interrupt, answer a request, apply a model selection, roll back, fork, compact and close."
    interface = ref.interface("harness_adapter")
    writes = [ref.component("harness_api").state("session")]
    effects = ["io"]
    pre = ["The caller checked the capability for any optional call."]
    post = [
        "Starting a turn returns once the harness accepted it. Its progress and its terminal status arrive as events."
        "Every call returns, or is abandoned, within a deadline the engine sets. An interrupt or a close is never queued behind another call and may cut short a call in flight, with one exception: an interrupt that arrives while the session closes waits for that close, which ends within the deadline."
        "A terminal event says whether the native thread is reusable or broken, and whether the harness dropped the prompt without acting on it."
        "An interrupt requested before the harness confirmed the turn started is held until that confirmation, then sent."
        "When the event stream ends, every turn, tool call, request and subagent the session had open has been reported terminal."
        "Opening a session says whether the user trusts its project. An adapter loads the project's own agent configuration only when the user does."
    ]
    errors = {
        Unsupported = "The harness lacks this operation. Capabilities already said so."
        SignInRequired = "The profile is not signed in. Nothing was started."
        ThreadInUse = "Another process holds the native thread. The caller must not fall back to a new thread."
        SteerDeclined = "The harness will not take this message mid-turn. The caller queues it as the next turn."
        InterruptTimeout = "The harness did not confirm the stop in time. The caller forces the session closed, which settles the turn."
        SessionStopped = "The process is gone. The thread stays recoverable and the next turn opens a new session."
    }
    preserves = [
        ref.invariant("capabilities_are_honest")
        ref.invariant("every_turn_settles")
        ref.invariant("child_processes_are_owned")
        ref.invariant("instances_are_isolated")
        ref.invariant("profile_sessions_are_capped")
    ]
}

ael.Decision("driver_and_session_split") {
    title = "Drivers open sessions, sessions host threads"
    statement = "The interface separates a per-profile driver from a per-process session, and a session may host many native threads."
    rationale = "Codex serves every thread of an account from one app-server and runs subagents as child threads in it, while Claude Code runs one process per thread. Only the adapter knows which, so the host must not assume one process per thread."
    rejected_alternatives = {
        one_process_per_thread = "Cannot model Codex subagents, which live in the parent's process, and would start an app-server per thread."
        one_optional_method_per_quirk = "An interface built this way grows an optional method for every quirk. botd starts from the twelve calls every harness maps to and adds extension traits only when a second harness needs one."
    }
    motivated_by = [ref.requirement("harness_neutral_core")]
    governs = [ref.interface("harness_adapter"), ref.component("harness_api")]
}

ael.Decision("normalized_events_not_native_frames") {
    title = "Adapters emit normalized events"
    statement = "Adapters translate native frames into one event vocabulary: session, thread and turn updates, transcript items (messages, reasoning, tool calls, file changes, plans, subagents), requests, usage, streaming deltas and a terminal event."
    rationale = "The engine folds one vocabulary. Options such as reasoning effort or fast mode stay an open list of per-model descriptors, so a new harness option needs no new field anywhere."
    rejected_alternatives = {
        pass_native_frames_to_engine = "Puts every harness's protocol knowledge in the engine."
        first_class_fields_per_option = "Each harness names and scopes its options differently, and ACP agents advertise theirs at runtime."
    }
    motivated_by = [ref.invariant("engine_is_harness_blind")]
    governs = [ref.interface("harness_adapter")]
}

ael.Decision("speak_the_cli_protocols_directly") {
    title = "Speak each CLI's stdio protocol directly"
    statement = "The Claude adapter spawns `claude` with stream-json input and output and implements its control protocol. The Codex adapter spawns `codex app-server` and implements its line-delimited JSON-RPC. The ACP adapter spawns an Agent Client Protocol agent, such as Mistral Vibe's `vibe-acp`, and implements ACP's JSON-RPC on its stdio. None uses a vendor SDK."
    rationale = "The vendor SDKs are JavaScript wrappers around these same child-process protocols. Speaking them directly keeps the binary free of a JavaScript runtime."
    rejected_alternatives = {
        node_sidecar_running_the_sdks = "Brings Node back as a runtime dependency of every turn."
        drive_the_interactive_tui_in_a_pty = "Scraping a terminal UI is fragile and loses structured approvals, usage and tool data."
    }
    motivated_by = [ref.constraint("rust_only"), ref.constraint("harness_protocols")]
    governs = [ref.component("harness_claude"), ref.component("harness_codex"), ref.component("harness_acp"), ref.component("harness_pi"), ref.component("harness_bitloop")]
    assumes = [ref.assumption("claude_stream_json_is_stable_enough"), ref.assumption("claude_transcript_files_are_readable")]
}

ael.Assumption("claude_stream_json_is_stable_enough") {
    title = "Claude's control protocol stays usable without the SDK"
    statement = "The `claude` CLI keeps accepting the stream-json control protocol the Agent SDK uses, and changes to it can be followed by reading new SDK releases."
    if_broken = "The Claude adapter stops working on a CLI update until it is patched. The adapter must detect an unknown CLI version at handshake and report it instead of misbehaving."
}

ael.Assumption("claude_transcript_files_are_readable") {
    title = "Claude session transcripts stay readable on disk"
    statement = "Claude Code keeps session transcripts as JSONL files under its config directory in a format the adapter can read and copy, which is how resume history, rollback and fork work without the SDK."
    if_broken = "Fork and rollback for Claude threads become unavailable and the adapter must stop declaring those capabilities."
}

ael.Operation(ref.component("harness_claude"), "run_cli") {
    title = "Run the Claude Code CLI"
    statement = "Runs one `claude` process per thread, feeds user messages and control requests as JSON lines on stdin, and maps its output lines to normalized events. Approvals and questions arrive as permission-prompt control requests and are answered on the same channel."
    interface = ref.interface("harness_adapter")
    effects = ["io"]
    post = [
        "Stop sends an interrupt request and then closes the process if it does not end the turn in time."
        "Plan mode surfaces the model's plan as a proposed-plan item and declines the tool call that would leave plan mode."
        "MCP server credentials are sent over the control channel after start, never on the command line."
        "In a project the user has not trusted, the CLI runs with `--setting-sources user`, so the project's settings files, their hooks and its `.mcp.json` servers are not loaded. `--bare` is not used for this, because it also drops the plan sign-in."
    ]
    preserves = [ref.invariant("capabilities_are_honest"), ref.invariant("instances_are_isolated"), ref.invariant("untrusted_projects_load_no_agent_config")]
}

ael.Operation(ref.component("harness_codex"), "run_app_server") {
    title = "Run the Codex app-server"
    statement = "Runs one `codex app-server` process per profile, shared by that profile's threads, and exchanges JSON-RPC requests, notifications and server requests with it, one JSON object per line."
    interface = ref.interface("harness_adapter")
    effects = ["io"]
    post = [
        "A request that times out retires the whole app-server, because its outcome is unknown. Every turn of that profile then ends as failed and retryable, including a bot's, and the next turn starts a new app-server."
        "The botd permission mode maps to Codex's approval policy and sandbox policy. No approval is answered automatically unless the mode the user chose makes Codex not ask."
        "A subagent is a child native thread in the same process, and interrupt and rollback reach it through its parent."
    ]
    preserves = [ref.invariant("capabilities_are_honest"), ref.invariant("instances_are_isolated")]
}

ael.Operation(ref.component("harness_acp"), "run_acp_agent") {
    title = "Run an ACP agent"
    statement = "Runs one agent process per thread and exchanges JSON-RPC requests, responses and notifications with it, one JSON object per line. The agent's `initialize` answer and the session it opens say what it can do, and botd advertises no client capability, so the agent keeps its own file and terminal access."
    interface = ref.interface("harness_adapter")
    effects = ["io"]
    post = [
        "The profile's capabilities are read from the agent once, when the profile is built, by starting it and opening one session in an empty scratch folder with no prompt and no MCP server, and the wait for its answer ends after ten seconds, so a silent agent cannot hold the server back from opening its socket. A profile whose agent is signed out or silent is logged as degraded and declares no permission mode until the server restarts. A permission mode is declared only when the agent's profile names it and the session lists it."
        "A permission request becomes a botd request with the agent's own option ids, and is answered only with one of them. A request still open when its turn is interrupted is answered as cancelled."
        "Stop sends `session/cancel` and waits for the prompt to end, sending it again while the turn runs on, and the turn is interrupted only when the agent says it was cancelled."
        "A thread limited to some kinds of tool runs only on an agent whose profile can limit its tools, by the agent's own allowlist in the environment of its process. For any other agent the thread fails to start, and no limit is emulated. The thread also fails to start when a file of the agent's own, in its home or in the project, sets which tools the agent has, because such a file outranks the environment's allowlist."
        "A session for a project botd does not trust fails to open when the agent's own trust store trusts that project, because the agent would load the project's configuration on its own. A project botd trusts and the agent does not is left alone."
        "A profile's fixed environment, such as the variable that turns an agent's telemetry off, replaces what the profile configures."
    ]
    preserves = [ref.invariant("capabilities_are_honest"), ref.invariant("instances_are_isolated")]
}

ael.Operation(ref.component("harness_pi"), "run_pi_rpc") {
    title = "Run pi in its RPC mode"
    statement = "Runs one `pi --mode rpc` process per thread and exchanges commands, responses and events with it, one JSON object per line, split on line feeds only. A command carries an id and its response repeats it. A turn is a `prompt` that ends at pi's `agent_settled`, not at `agent_end`, because pi can still retry, compact and run queued messages after a run ends."
    interface = ref.interface("harness_adapter")
    effects = ["io"]
    post = [
        "Only full_access is offered, because pi asks before nothing, and a thread in another mode fails to start. A dialog an extension of the user's opens is dismissed, never answered, and pi opens no request of its own."
        "Stop sends `clear_queue` and `abort`, and the turn is interrupted when pi settles aborted. Steer sends `steer`, text only. A model is set from the models pi lists, and a `thinking` option is set as pi's thinking level. Compact sends `compact`. Fork and rollback are not offered: pi forks by switching its own process to the copy and names its cut points by entry, which botd's turns do not map to."
        "A thread's session is a file in a folder botd gives the profile under its data folder, and the thread records pi's session id. A new process opens the file whose name carries that id with `switch_session` and fails when pi lands on another session. A recorded session pi has no file for is replaced by the new session."
        "pi is given an allowlist of exactly the built-in tools of the kinds the thread allows, so no tool of an extension or of pi's own MCP servers is offered, and pi has no web tool. A thread limited to some kinds of tool, or with botd's tools, loads none of the user's extensions, because an extension could widen the tool set while it runs, and loads no MCP support of pi's, so no server in a user's or a project's mcp.json starts. The probe starts pi with no session, extension, MCP server or tool, and ends after ten seconds."
        "A project botd does not trust is started with pi's switch that ignores the project's own settings, extensions, skills and MCP servers. A project botd trusts is left to pi's own trust decision, and pi is never told to approve a project."
        "pi runs with PI_OFFLINE set, its folder in PI_CODING_AGENT_DIR and no PI_CODING_AGENT, whatever the profile configures. No credential and no token is on a command line."
        "botd's tool endpoint reaches pi as tools `mcp__botd__<tool>` that a small extension file botd writes to a folder only its user can read registers itself, calling the endpoint over HTTP MCP with the thread's token. pi's own MCP support is not loaded, so no mcp.json is read and none can replace or reach the endpoint. The token is never in pi's environment or in the extension: it is in a second file of the folder that the extension reads once and deletes. The profile's configured secrets, which are in pi's environment and so in its commands', and the token are replaced in everything pi reports, including its error output, before botd records it. The folder is removed when the session ends."
    ]
    preserves = [
        ref.invariant("capabilities_are_honest")
        ref.invariant("instances_are_isolated")
        ref.invariant("every_turn_settles")
        ref.invariant("child_processes_are_owned")
    ]
}

ael.Operation(ref.component("harness_bitloop"), "run_api_loop") {
    title = "Run the API loop"
    statement = "Runs each turn as a task of the session, with Bitloop's loop: it appends the user's message to the thread's conversation file, sends the conversation to the model API, streams the reply, runs the tools the model called and sends the results, until the model answers without a tool call. No child process runs the loop. Every `bash` command, and the `search` script, is a child process in a group of its own, recorded in the process ledger, in the thread's folder, with the profile's environment less its API key."
    interface = ref.interface("harness_adapter")
    effects = ["io"]
    post = [
        "The conversation is an append-only JSONL file under botd's data folder, one line per entry with its id and its parent's id and one marker line per botd turn. Resume reads it. Rollback appends a line that points back at the end of a turn. Fork copies the entries up to a turn into a file of its own. Compact asks the model for a summary and appends it, and the next request starts from it. No line is rewritten. A last line a crash cut short is cut off the file when it is opened to continue, every line is on disk before the loop acts on it, and a tool call with no reply is answered as interrupted in the next request. A recorded conversation id that is not a plain id fails the thread."
        "The model is offered only the built-in tools of the kinds the thread allows, `read`, `grep`, `find` and `ls` for `read`, `edit` and `write` for `edit`, `bash` for `shell`, `fetch` for `web` and `search` for `web` when the profile has a search script. A call to any other tool is answered as an error and never run. The tools of botd's tool endpoint are offered under a `botd__` prefix whatever the kinds, and run without asking."
        "`approval_required` asks before `edit`, `write`, `bash` and `fetch`, `auto_accept_edits` asks before `bash`, and `full_access` asks nothing. The ask is a request with the options allow and deny, and only the user's answer settles it. It names the file an `edit` or `write` would really touch and shows the change, and for `fetch` the URL. `auto` is not offered."
        "The file tools refuse the credential files of every configured profile and the daemon's own `/proc` entries by any path to them, and may otherwise leave the thread's folder. Whatever a tool brings back is stripped of every configured secret and the thread's tool token before the model sees it or the conversation keeps it. `fetch` does not reach loopback, private, shared, link-local, unspecified or multicast addresses, by address, by name or by redirect, except the host of `base_url` and the hosts the profile lists, and reads a body only up to a cap."
        "A model stream that ends before its end marker or a finish reason fails the turn, and no call in it is run."
        "An interrupt ends the model call and the running command, terminates the command's process group, withdraws any open request, and only then reports the turn interrupted. Closing the session does the same for every turn. Dropping the session ends its tasks, which kills the groups."
        "A message sent while a turn runs joins the conversation before the next model call, and one that arrives after the loop decided to stop is declined."
        "The API key is read from the profile's environment, sent only to the provider's `base_url`, and never logged, put on a command line, or passed to a command. botd's tool endpoint is reached without the profile's proxy, so its token passes through none."
        "Each model call's token counts are added to the turn's usage."
    ]
    preserves = [
        ref.invariant("capabilities_are_honest")
        ref.invariant("instances_are_isolated")
        ref.invariant("requests_are_never_auto_answered")
        ref.invariant("every_turn_settles")
        ref.invariant("child_processes_are_owned")
    ]
}
