import ael
import ael.impl
import ael.ref

# ---------------------------------------------------------------------------
# botd: a Rust server and a ratatui terminal client for coding agents.
# This file holds what spans subsystems: intent, the component map, the
# boundaries between components, and the decisions behind them.
# Subsystem detail lives in core/, net/, harness/, config/ and tui/.
# ---------------------------------------------------------------------------

# ---- Intent: what the system delivers --------------------------------------

ael.Requirement("drive_installed_agents") {
    title = "Drive installed coding agents"
    statement = "Run coding-agent threads on the harnesses the user has already installed and signed in to, with turns, streaming output, tool activity, approvals and questions."
    rationale = "botd resells nothing. It is a home for the subscriptions the user already has."
}

ael.Requirement("server_outlives_clients") {
    title = "Server outlives clients"
    statement = "A long-lived server owns every thread, so agents keep working when no client is attached and a client that attaches later sees the full history."
    rationale = "The user starts work at a desk and checks on it from a phone. Work must not depend on one terminal staying open."
}

ael.Requirement("multi_client_attach") {
    title = "Several clients at once"
    statement = "Several clients attach to one server at the same time and each sees the same threads converge to the same state."
    rationale = "A Rex pane on the desktop and the Rex phone app are often open on the same thread."
}

ael.Requirement("remote_attach") {
    title = "Attach from another machine"
    statement = "A client on one machine attaches to a server on another, through a command bridge such as SSH or Rex, or through a paired TCP connection, with no hosted relay."
    rationale = "The server runs on a home machine and the user works from elsewhere."
}

ael.Requirement("durable_threads") {
    title = "Durable threads"
    statement = "Threads, turns, messages, approvals and checkpoints survive a server crash or restart and resume from the last durable event."
    rationale = "Agent work is long and expensive. Losing it to a restart is not acceptable."
}

ael.Requirement("harness_neutral_core") {
    title = "Harness-neutral core"
    statement = "Every harness is driven through one adapter interface that fits botd's own agent loop, ACP agents and coding agent CLIs such as Claude Code, Codex and pi. botd's own loop, calling an inference provider the owner chooses with the owner's API key, is the primary harness: when no model is named, a profile on it is the default before any wrapped CLI. A wrapped CLI runs a vendor's agent on a vendor's sign-in, so it serves one person on their own machine."
    rationale = "Adding a harness must be a new adapter crate, never a change to orchestration or the client. A daemon that a household or a team shares must run on inference its owners control and can see, not on one person's plan login."
}

ael.Requirement("workspace_safety_net") {
    title = "Checkpoints, diffs and revert"
    statement = "Each turn's file changes are captured as a checkpoint that can be diffed and reverted, and threads can run in their own git worktree and branch."
    rationale = "The user lets agents edit freely only when every edit can be inspected and undone."
}

ael.Requirement("orchestration_beyond_chat") {
    title = "Orchestration beyond one chat"
    statement = "Bots, their tasks and worker threads, profiles (named presets for worker threads), scheduled tasks, routines and scripts are server features that any client can start, watch and stop. Workflows, fan-out of one prompt to several profiles, shared terminal sessions and pull-request features are intended and not yet specified."
    rationale = "Orchestration that lives in a client dies with that client."
}

ael.Requirement("xdg_config_and_storage") {
    title = "XDG config and storage"
    statement = "All configuration, data, state, cache and runtime files live in XDG base directories under the name botd, and every configuration key is declared in one typed schema."
    rationale = "The user wants a standard, inspectable layout and a config file that is the whole truth."
}

ael.Requirement("lives_beside_terminal_tools") {
    title = "Lives beside the terminal's own tools"
    statement = "The client leaves tabs and splits to the terminal and opens the user's own tools for diffs, Git, Markdown and files instead of drawing its own. Each `bot` instance shows the bot, session or thread its command named, whatever directory it started in and whatever other instances show."
    rationale = "The user works in the terminal ecosystem and wants a tab per bot with tools such as ydiff, lazygit and leaf beside it. A client that switches what it shows because of another tab, or that rebuilds tools the user already chose, gets in the way."
}

ael.Requirement("any_work_not_only_code") {
    title = "Any work, not only code"
    statement = "A project is any directory. Bots, tasks, artifacts, memory and the archive assume nothing about code, and features that need Git (checkpoints, worktrees, diffs, revert) are offered only where the directory is a Git repository."
    rationale = "Coding is the first use, but the user hands bots any kind of project."
}

ael.Requirement("terminal_native_client") {
    title = "Terminal-native client"
    statement = "The client is a full-screen terminal application that shows one bot or session at a time: its conversation in the main pane, its tasks in a pane on the right, and a picker that floats over the middle to switch between bots and sessions. It has a context options bar, vim motions, a key help screen, and every action reachable by key and by pointer."
    rationale = "The user works in the terminal and rejects a browser or Electron shell for this job."
}

ael.Requirement("any_terminal_rex_first") {
    title = "Any terminal, Rex first"
    statement = "The client works in any terminal that supports standard sequences, and adds Rex features (program status, opening links on the viewing device, tab names, resume commands, new tabs and splits) when it detects Rex."
    rationale = "Rex is the user's terminal, including its phone app, but botd must not require it."
}

ael.Requirement("bots_remember") {
    title = "Bots remember"
    statement = "Each bot has a persistent memory that outlives its threads and its harness sessions. botd does not keep that memory itself. It reaches a memory server through the Priming standard and the memory protocol: before each turn of a thread the bot owns it asks for a priming and puts it in front of the turn, and after the turn it records what happened. botmemd, shipped with botd, is the server it uses unless the user names another."
    rationale = "A bot is worth delegating to only if it knows what it learned last week. Memory must work with no setup, and must be replaceable whole, because better memory servers will come."
}

ael.Requirement("bots_have_souls") {
    title = "Bots have souls"
    statement = "A bot may have a soul: a Markdown file the user writes beside its bot file, saying how it sounds, what it values and what it will not do. botd puts it ahead of the bot's instructions and its priming in every thread the bot runs in. A bot changes its own soul only as its `[access] soul` setting allows, and every change is recorded with its diff."
    rationale = "A voice and values that hold across every thread make a bot worth talking to, and other bot systems found a plain soul file works. It belongs to the bot's declaration, open in the config directory, not hidden in memory or in code."
}

ael.Requirement("memory_works_out_of_the_box") {
    title = "Memory works out of the box, and can be swapped"
    statement = "Installing botd installs botmemd, a memory daemon that runs as its own user service beside `botd`, and botd is configured to use it. Setting `memory.server` to any server that speaks Priming and the memory protocol replaces it, and botmemd can then be turned off."
    rationale = "The user wants something useful from the first run without hiding a backing process, and wants to move to a better memory system without changing botd."
}

ael.Requirement("see_and_fix_memory") {
    title = "See and fix what a bot remembers"
    statement = "The user can list, read, edit, pin, forget, export and import a bot's memories with `bot memory`, whichever memory server holds them, as long as it speaks the memory protocol."
    rationale = "Memory a person cannot see or correct is a backing process that is hard to understand, which the user rejects."
}

ael.Requirement("open_protocol") {
    title = "Open protocols for any front end or server"
    statement = "botd's protocols are published as open specifications, versioned apart from the code: the wire protocol between a server and its front ends, and the agent tool endpoint between a server and the agents it runs. Anyone can write a front end in any language, including a graphical one, and anyone can write a server, with its own harness and agents, that every conforming front end can use. botd's own TUI and command line use nothing outside these protocols."
    rationale = "botd is a backing daemon for bots, always running, that anybody, a person or an agent, can attach to. Attaching is only open to anybody if the protocols are shared the way a terminal's protocol is shared by many emulators and many programs, so different people's daemons and front ends can form one ecosystem."
}

ael.Requirement("usable_at_phone_width") {
    title = "Usable at phone width"
    statement = "Every screen stays usable at 40 columns, and every action has a tap target there."
    rationale = "The Rex phone app shrinks the pane to the phone's size and has no hardware keyboard shortcuts."
}

# ---- Constraints ------------------------------------------------------------

ael.Constraint("rust_only") {
    title = "Rust only"
    statement = "The product is built from Rust crates in one Cargo workspace. No Node, Electron, web or mobile runtime ships with it."
    rationale = "A single native runtime keeps the daemon small, fast to start and cheap to leave running."
    category = "policy"
    scope = [ref.component("workspace")]
}

ael.Constraint("unix_first") {
    title = "Unix first"
    statement = "The server and client target macOS and Linux and may rely on Unix domain sockets, POSIX file permissions and signals."
    rationale = "Local trust rests on socket file permissions. Windows support would need a different local transport and is not planned."
    category = "platform"
    scope = [ref.component("server"), ref.component("client"), ref.component("config")]
}

ael.Constraint("harness_protocols") {
    title = "Harness CLIs set the protocol"
    statement = "Each harness is reached through the stdio protocol its own CLI exposes, at the versions the adapter declares it supports. An ACP agent is reached through the Agent Client Protocol, at the protocol version botd speaks. pi is reached through its RPC mode, with commands the adapter checks pi answers, and a pi that does not is reported, never guessed at."
    rationale = "botd does not control these protocols. An adapter must detect an unsupported CLI version and report it, never guess."
    category = "compatibility"
    scope = [ref.component("harness_claude"), ref.component("harness_codex"), ref.component("harness_acp"), ref.component("harness_pi")]
}

# ---- Cross-cutting invariants ----------------------------------------------

ael.Invariant("no_unsolicited_egress") {
    title = "No unsolicited network egress"
    statement = "botd opens no outbound network connection of its own. Network traffic comes only from harness and git child processes, the model API at the `base_url` of a `bitloop` profile's provider the user configured (with the pages a thread's `web` tool fetches, for a thread the user allowed `web`), listeners the user configured (the webhook listener among them), bridges the user configured, the `command` and `webhook` notifiers the user configured under `[notify]`, daemons an owner linked, and the configured memory server (botmemd's local socket by default)."
    rationale = "No telemetry, no update pings and no hosted relay. The user can verify this by reading the config."
    category = "security"
    scope = [ref.component("workspace")]
}

ael.Invariant("clients_see_only_the_wire") {
    title = "Clients see only the wire protocol"
    statement = "A client reads and changes server state only through the wire protocol. No client code opens the store, a harness process or a project's git repository."
    rationale = "A remote client has no other path. A local shortcut would make local and remote behave differently."
    category = "consistency"
    scope = [ref.component("client"), ref.component("tui")]
}

ael.Invariant("engine_is_harness_blind") {
    title = "Orchestration is harness-blind"
    statement = "Orchestration and clients branch on declared harness capabilities and never on a harness's name or harness kind."
    rationale = "A harness-name branch outside an adapter is the start of every harness needing a change to the core."
    category = "consistency"
    scope = [ref.component("engine"), ref.component("domain"), ref.component("protocol"), ref.component("tui")]
}

ael.Invariant("requests_are_never_auto_answered") {
    title = "Approvals are never answered for the user"
    statement = "The server never answers a harness approval or question on the user's behalf. A request resolves only by a client command, by the harness withdrawing it, or by the turn ending."
    rationale = "A permission mode the harness lacks must be shown as unavailable. Emulating it by auto-approving hides a safety downgrade."
    category = "security"
    scope = [ref.component("engine"), ref.component("harness_api")]
}

# ---- Components -------------------------------------------------------------

ael.Component("workspace") {
    title = "botd workspace"
    statement = "Logical root of the Cargo workspace. It owns no files and exists so system-wide rules have a scope."
    preserves = [ref.invariant("no_unsolicited_egress")]
}

ael.Component("domain") {
    title = "Domain model"
    statement = "Pure types and functions for the domain: identifiers, commands, events, capabilities and the reducers that fold events into read models."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    forbids = [
        ael.Forbid(ref.component("store")) { per = [ref.decision("pure_domain_core")] }
        ael.Forbid(ref.component("engine")) { per = [ref.decision("pure_domain_core")] }
        ael.Forbid(ref.component("vcs")) { per = [ref.decision("pure_domain_core")] }
        ael.Forbid(ref.component("harness_api")) { per = [ref.decision("pure_domain_core")] }
        ael.Forbid(ref.component("protocol")) { per = [ref.decision("pure_domain_core")] }
        ael.Forbid(ref.component("config")) { per = [ref.decision("pure_domain_core")] }
        ael.Forbid(ref.component("server")) { per = [ref.decision("pure_domain_core")] }
        ael.Forbid(ref.component("client")) { per = [ref.decision("pure_domain_core")] }
        ael.Forbid(ref.component("tui")) { per = [ref.decision("pure_domain_core")] }
        ael.Forbid(ref.component("harness_claude")) { per = [ref.decision("pure_domain_core")] }
        ael.Forbid(ref.component("harness_codex")) { per = [ref.decision("pure_domain_core")] }
        ael.Forbid(ref.component("harness_acp")) { per = [ref.decision("pure_domain_core")] }
        ael.Forbid(ref.component("harness_pi")) { per = [ref.decision("pure_domain_core")] }
        ael.Forbid(ref.component("harness_bitloop")) { per = [ref.decision("pure_domain_core")] }
    ]
}

ael.Component("config") {
    title = "Configuration and paths"
    statement = "Resolves XDG paths and loads, validates, edits and documents the typed configuration schema."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    uses = [
        ael.Use(ref.component("domain")) { purpose = "The events a notifier takes and the loopback host check, which the wire, the config and the server share." }
    ]
    implements = [ref.interface("config_file"), ref.interface("xdg_layout")]
    satisfies = [ref.requirement("xdg_config_and_storage")]
    forbids = [
        ael.Forbid(ref.component("engine")) { reason = "Config is a leaf that both the server and the client load. It must not pull in server code." }
        ael.Forbid(ref.component("store")) { per = [ref.decision("config_file_is_the_source")] }
        ael.Forbid(ref.component("server")) { reason = "Config is a leaf that both the server and the client load." }
        ael.Forbid(ref.component("tui")) { reason = "Config is a leaf that both the server and the client load." }
        ael.Forbid(ref.component("vcs")) { reason = "Config is a leaf that both the server and the client load. It must not pull in server code." }
        ael.Forbid(ref.component("harness_api")) { reason = "Config is a leaf that both the server and the client load. It must not pull in server code." }
        ael.Forbid(ref.component("harness_claude")) { reason = "Config is a leaf that both the server and the client load. It must not pull in server code." }
        ael.Forbid(ref.component("harness_codex")) { reason = "Config is a leaf that both the server and the client load. It must not pull in server code." }
        ael.Forbid(ref.component("harness_acp")) { reason = "Config is a leaf that both the server and the client load. It must not pull in server code." }
        ael.Forbid(ref.component("harness_pi")) { reason = "Config is a leaf that both the server and the client load. It must not pull in server code." }
        ael.Forbid(ref.component("harness_bitloop")) { reason = "Config is a leaf that both the server and the client load. It must not pull in server code." }
        ael.Forbid(ref.component("protocol")) { reason = "Config is a leaf below the protocol and the client runtime." }
        ael.Forbid(ref.component("client")) { reason = "Config is a leaf below the protocol and the client runtime." }
    ]
}

ael.Component("store") {
    title = "Event store"
    statement = "Durable append-only event log with read-model tables, the activity log of finer steps, and attachment files, in one PostgreSQL database: a cluster botd manages under the XDG data directory by default, or the user's own server."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    uses = [
        ael.Use(ref.component("domain")) { purpose = "Persists domain events and applies domain reducers to read-model rows." }
        ael.Use(ref.component("postgres")) { purpose = "Every table, view, role and policy, over the owner-only Unix socket of the managed cluster or the address in `store.database`." }
    ]
    implements = [ref.interface("event_log_format")]
    satisfies = [ref.requirement("durable_threads")]
    forbids = [
        ael.Forbid(ref.component("engine")) { reason = "The store is called by the engine and never calls back into it." }
        ael.Forbid(ref.component("harness_api")) { reason = "The store persists domain events, not harness traffic." }
        ael.Forbid(ref.component("protocol")) { per = [ref.decision("stored_format_is_not_the_wire_format")] }
        ael.Forbid(ref.component("server")) { reason = "The store has no knowledge of connections." }
        ael.Forbid(ref.component("client")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("tui")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("vcs")) { reason = "Git state lives in the repository, not in the store." }
        ael.Forbid(ref.component("harness_claude")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("harness_codex")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("harness_acp")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("harness_pi")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("harness_bitloop")) { per = [ref.invariant("engine_is_harness_blind")] }
    ]
}

ael.Component("harness_api") {
    title = "Harness adapter interface"
    statement = "The traits and normalized event types every harness adapter implements, with shared child-process supervision. The capability types themselves live in the domain crate, because clients branch on them and may not depend on this one."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    uses = [ael.Use(ref.component("domain")) { purpose = "Adapters emit normalized events in domain vocabulary." }]
    implements = [ref.interface("harness_adapter")]
    satisfies = [ref.requirement("harness_neutral_core")]
    forbids = [
        ael.Forbid(ref.component("store")) { reason = "Adapters emit events. Only the engine decides what is persisted." }
        ael.Forbid(ref.component("engine")) { reason = "The interface is below the engine." }
        ael.Forbid(ref.component("protocol")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("server")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("tui")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("vcs")) { reason = "The engine calls vcs. Adapters do not." }
        ael.Forbid(ref.component("client")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("harness_claude")) { reason = "The interface is below every adapter." }
        ael.Forbid(ref.component("harness_codex")) { reason = "The interface is below every adapter." }
        ael.Forbid(ref.component("harness_acp")) { reason = "The interface is below every adapter." }
        ael.Forbid(ref.component("harness_pi")) { reason = "The interface is below every adapter." }
        ael.Forbid(ref.component("harness_bitloop")) { reason = "The interface is below every adapter." }
    ]
}

ael.Component("harness_claude") {
    title = "Claude Code adapter"
    statement = "Drives the Claude Code CLI as a child process and maps its stream to normalized harness events."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    uses = [
        ael.Use(ref.component("harness_api")) { via = [ref.interface("harness_adapter")] }
        ael.Use(ref.component("claude_cli")) { purpose = "Spawns the CLI and speaks its stdio protocol." }
    ]
    forbids = [
        ael.Forbid(ref.component("harness_codex")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("harness_acp")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("harness_pi")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("harness_bitloop")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("engine")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("store")) { reason = "Adapters emit events. Only the engine decides what is persisted." }
        ael.Forbid(ref.component("server")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("vcs")) { reason = "The engine calls vcs. Adapters do not." }
        ael.Forbid(ref.component("protocol")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("client")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("tui")) { reason = "Adapters have no knowledge of clients." }
    ]
}

ael.Component("harness_codex") {
    title = "Codex adapter"
    statement = "Drives the Codex app-server as a child process and maps its JSON-RPC traffic to normalized harness events."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    uses = [
        ael.Use(ref.component("harness_api")) { via = [ref.interface("harness_adapter")] }
        ael.Use(ref.component("codex_cli")) { purpose = "Spawns the app-server and speaks its stdio protocol." }
    ]
    forbids = [
        ael.Forbid(ref.component("harness_claude")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("harness_acp")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("harness_pi")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("harness_bitloop")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("engine")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("store")) { reason = "Adapters emit events. Only the engine decides what is persisted." }
        ael.Forbid(ref.component("server")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("vcs")) { reason = "The engine calls vcs. Adapters do not." }
        ael.Forbid(ref.component("protocol")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("client")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("tui")) { reason = "Adapters have no knowledge of clients." }
    ]
}

ael.Component("harness_acp") {
    title = "ACP adapter"
    statement = "Drives any Agent Client Protocol agent, such as Mistral Vibe's `vibe-acp`, as a child process and maps its JSON-RPC traffic to normalized harness events. What an agent can do comes from its own `initialize` answer and the session it opens, plus a table of what botd knows about agents it knows by name."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    uses = [
        ael.Use(ref.component("harness_api")) { via = [ref.interface("harness_adapter")] }
        ael.Use(ref.component("acp_agent")) { purpose = "Spawns the agent and speaks ACP on its stdio." }
    ]
    forbids = [
        ael.Forbid(ref.component("harness_bitloop")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("harness_pi")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("harness_claude")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("harness_codex")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("engine")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("store")) { reason = "Adapters emit events. Only the engine decides what is persisted." }
        ael.Forbid(ref.component("server")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("vcs")) { reason = "The engine calls vcs. Adapters do not." }
        ael.Forbid(ref.component("protocol")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("client")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("tui")) { reason = "Adapters have no knowledge of clients." }
    ]
}

ael.Component("harness_pi") {
    title = "pi adapter"
    statement = "Drives pi, a small open coding agent with many inference providers, through `pi --mode rpc` as a child process and maps its JSON-line commands, responses and events to normalized harness events. pi asks before nothing, so the adapter offers only the full_access permission mode."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    uses = [
        ael.Use(ref.component("harness_api")) { via = [ref.interface("harness_adapter")] }
        ael.Use(ref.component("pi_cli")) { purpose = "Spawns pi in its RPC mode and speaks JSON lines on its stdio." }
    ]
    forbids = [
        ael.Forbid(ref.component("harness_bitloop")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("harness_acp")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("harness_claude")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("harness_codex")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("engine")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("store")) { reason = "Adapters emit events. Only the engine decides what is persisted." }
        ael.Forbid(ref.component("server")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("vcs")) { reason = "The engine calls vcs. Adapters do not." }
        ael.Forbid(ref.component("protocol")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("client")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("tui")) { reason = "Adapters have no knowledge of clients." }
    ]
}

ael.Component("harness_bitloop") {
    title = "Bitloop adapter"
    statement = "Runs Bitloop, botd's own agent loop, as a harness against a model API, Mistral's or any OpenAI-compatible server, with the user's API key. It ties the loop to botd: the harness driver and session, the tools and their kinds, the system prompt and skills, botd's tool endpoint, approvals as harness requests, and `bash` and `search` as child processes in the process ledger. It keeps each conversation as a Bitloop conversation file in botd's data folder. Only `bash` and `search` start child processes."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    uses = [
        ael.Use(ref.component("harness_api")) { via = [ref.interface("harness_adapter")] }
        ael.Use(ref.component("bitloop")) { purpose = "The loop, the provider and the conversation file." }
        ael.Use(ref.component("bitloop_tools")) { purpose = "The file tools, `fetch`, and their guards." }
        ael.Use(ref.component("model_api")) { purpose = "Builds the provider's HTTP client with the profile's proxy, and lists its models." }
    ]
    forbids = [
        ael.Forbid(ref.component("harness_claude")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("harness_codex")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("harness_acp")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("harness_pi")) { reason = "Adapters are independent. Shared code belongs in harness_api." }
        ael.Forbid(ref.component("engine")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("store")) { reason = "Adapters emit events. Only the engine decides what is persisted. The conversation file is the adapter's own record, in botd's data folder." }
        ael.Forbid(ref.component("server")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("vcs")) { reason = "The engine calls vcs. Adapters do not." }
        ael.Forbid(ref.component("protocol")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("client")) { reason = "Adapters have no knowledge of clients." }
        ael.Forbid(ref.component("tui")) { reason = "Adapters have no knowledge of clients." }
    ]
}

ael.Component("bitloop") {
    title = "Bitloop"
    statement = "botd's agent loop as a library any program can link: the chat completions wire formats, a provider with its key, the conversation as an append-only JSONL file, and the loop, which sends the conversation, streams the reply, has its caller run each tool call, and loops until the model answers without a tool call or the turn is interrupted. The caller implements a host trait for the model, mid-turn messages, events and tool calls. It starts no process and sends requests only to the provider's `base_url`."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    uses = [
        ael.Use(ref.component("model_api")) { purpose = "Sends the conversation and reads the streamed reply, with the provider's key." }
    ]
    forbids = [
        ael.Forbid(ref.component("domain")) { reason = "Bitloop is a library other programs link. It knows nothing of botd." }
        ael.Forbid(ref.component("config")) { reason = "Bitloop is a library other programs link. It knows nothing of botd." }
        ael.Forbid(ref.component("store")) { reason = "Bitloop is a library other programs link. It knows nothing of botd." }
        ael.Forbid(ref.component("engine")) { reason = "Bitloop is a library other programs link. It knows nothing of botd." }
        ael.Forbid(ref.component("server")) { reason = "Bitloop is a library other programs link. It knows nothing of botd." }
        ael.Forbid(ref.component("protocol")) { reason = "Bitloop is a library other programs link. It knows nothing of botd." }
        ael.Forbid(ref.component("client")) { reason = "Bitloop is a library other programs link. It knows nothing of botd." }
        ael.Forbid(ref.component("tui")) { reason = "Bitloop is a library other programs link. It knows nothing of botd." }
        ael.Forbid(ref.component("harness_api")) { reason = "Bitloop is a library other programs link. It knows nothing of botd." }
        ael.Forbid(ref.component("vcs")) { reason = "Bitloop is a library other programs link. It knows nothing of botd." }
        ael.Forbid(ref.component("memory")) { reason = "Bitloop is a library other programs link. It knows nothing of botd." }
        ael.Forbid(ref.component("harness_claude")) { reason = "Bitloop is a library other programs link. It knows nothing of botd." }
        ael.Forbid(ref.component("harness_codex")) { reason = "Bitloop is a library other programs link. It knows nothing of botd." }
        ael.Forbid(ref.component("harness_acp")) { reason = "Bitloop is a library other programs link. It knows nothing of botd." }
        ael.Forbid(ref.component("harness_pi")) { reason = "Bitloop is a library other programs link. It knows nothing of botd." }
        ael.Forbid(ref.component("harness_bitloop")) { reason = "The adapter uses Bitloop, never the reverse." }
        ael.Forbid(ref.component("bitloop_tools")) { reason = "The loop knows no tool. The caller offers its own." }
    ]
}

ael.Component("bitloop_tools") {
    title = "Bitloop workspace tools"
    statement = "The file tools `read`, `grep`, `find`, `ls`, `edit` and `write`, `fetch`, and what the model is told of a command, with their guards: credential files the file tools refuse by any path, secrets stripped from what a tool brings back, and a `fetch` kept off the local network. It starts no process."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    forbids = [
        ael.Forbid(ref.component("domain")) { reason = "Bitloop's tools are a library other programs link. They know nothing of botd." }
        ael.Forbid(ref.component("config")) { reason = "Bitloop's tools are a library other programs link. They know nothing of botd." }
        ael.Forbid(ref.component("store")) { reason = "Bitloop's tools are a library other programs link. They know nothing of botd." }
        ael.Forbid(ref.component("engine")) { reason = "Bitloop's tools are a library other programs link. They know nothing of botd." }
        ael.Forbid(ref.component("server")) { reason = "Bitloop's tools are a library other programs link. They know nothing of botd." }
        ael.Forbid(ref.component("protocol")) { reason = "Bitloop's tools are a library other programs link. They know nothing of botd." }
        ael.Forbid(ref.component("client")) { reason = "Bitloop's tools are a library other programs link. They know nothing of botd." }
        ael.Forbid(ref.component("tui")) { reason = "Bitloop's tools are a library other programs link. They know nothing of botd." }
        ael.Forbid(ref.component("harness_api")) { reason = "Bitloop's tools are a library other programs link. They know nothing of botd." }
        ael.Forbid(ref.component("vcs")) { reason = "Bitloop's tools are a library other programs link. They know nothing of botd." }
        ael.Forbid(ref.component("memory")) { reason = "Bitloop's tools are a library other programs link. They know nothing of botd." }
        ael.Forbid(ref.component("harness_claude")) { reason = "Bitloop's tools are a library other programs link. They know nothing of botd." }
        ael.Forbid(ref.component("harness_codex")) { reason = "Bitloop's tools are a library other programs link. They know nothing of botd." }
        ael.Forbid(ref.component("harness_acp")) { reason = "Bitloop's tools are a library other programs link. They know nothing of botd." }
        ael.Forbid(ref.component("harness_pi")) { reason = "Bitloop's tools are a library other programs link. They know nothing of botd." }
        ael.Forbid(ref.component("harness_bitloop")) { reason = "The adapter uses the tools, never the reverse." }
        ael.Forbid(ref.component("bitloop")) { reason = "The tools need no loop, so a program can take them alone." }
    ]
}

ael.Component("vcs") {
    title = "Git and checkpoints"
    statement = "Runs git for project status, branches, worktrees, diffs and per-turn checkpoints."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    uses = [
        ael.Use(ref.component("domain")) { purpose = "Returns results in domain types." }
        ael.Use(ref.component("git_cli")) { purpose = "Every git operation is a git child process." }
    ]
    satisfies = [ref.requirement("workspace_safety_net")]
    forbids = [
        ael.Forbid(ref.component("store")) { reason = "Git state lives in the repository. The engine records what happened." }
        ael.Forbid(ref.component("engine")) { reason = "The engine calls vcs, never the reverse." }
        ael.Forbid(ref.component("server")) { reason = "vcs has no knowledge of clients." }
        ael.Forbid(ref.component("harness_api")) { reason = "vcs runs git and knows nothing about harnesses." }
        ael.Forbid(ref.component("harness_claude")) { reason = "vcs runs git and knows nothing about harnesses." }
        ael.Forbid(ref.component("harness_codex")) { reason = "vcs runs git and knows nothing about harnesses." }
        ael.Forbid(ref.component("harness_acp")) { reason = "vcs runs git and knows nothing about harnesses." }
        ael.Forbid(ref.component("harness_pi")) { reason = "vcs runs git and knows nothing about harnesses." }
        ael.Forbid(ref.component("harness_bitloop")) { reason = "vcs runs git and knows nothing about harnesses." }
        ael.Forbid(ref.component("protocol")) { reason = "vcs has no knowledge of clients." }
        ael.Forbid(ref.component("client")) { reason = "vcs has no knowledge of clients." }
        ael.Forbid(ref.component("tui")) { reason = "vcs has no knowledge of clients." }
    ]
}

ael.Component("engine") {
    title = "Orchestration engine"
    statement = "Accepts commands, decides events, persists them, supervises harness sessions and runs subagents, workflows and scheduled tasks."
    parent = ref.component("workspace")
    runtime = "tokio_tasks_in_server_process"
    uses = [
        ael.Use(ref.component("domain")) { purpose = "Commands, events and reducers." }
        ael.Use(ref.component("store")) { purpose = "Appends events and reads snapshots." }
        ael.Use(ref.component("harness_api")) { via = [ref.interface("harness_adapter")] }
        ael.Use(ref.component("vcs")) { purpose = "Checkpoints, worktrees and diffs." }
        ael.Use(ref.component("config")) { purpose = "Reads profiles and engine settings." }
        ael.Use(ref.component("memory")) { purpose = "Primes the turns of threads a bot owns and records them." }
    ]
    satisfies = [
        ref.requirement("drive_installed_agents")
        ref.requirement("server_outlives_clients")
        ref.requirement("orchestration_beyond_chat")
    ]
    preserves = [ref.invariant("engine_is_harness_blind"), ref.invariant("requests_are_never_auto_answered")]
    forbids = [
        ael.Forbid(ref.component("harness_claude")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("harness_codex")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("harness_acp")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("harness_pi")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("harness_bitloop")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("protocol")) { per = [ref.decision("engine_is_a_library")] }
        ael.Forbid(ref.component("server")) { per = [ref.decision("engine_is_a_library")] }
        ael.Forbid(ref.component("client")) { per = [ref.decision("engine_is_a_library")] }
        ael.Forbid(ref.component("tui")) { per = [ref.decision("engine_is_a_library")] }
    ]
}

ael.Component("protocol") {
    title = "Wire protocol"
    statement = "Message types, framing, versioning and the codec for the client-server protocol, shared by the server and every client."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    uses = [ael.Use(ref.component("domain")) { purpose = "Wire messages carry domain commands, events and read models." }]
    implements = [ref.interface("wire_protocol")]
    satisfies = [ref.requirement("open_protocol")]
    forbids = [
        ael.Forbid(ref.component("store")) { per = [ref.decision("stored_format_is_not_the_wire_format")] }
        ael.Forbid(ref.component("engine")) { reason = "The protocol crate is linked into clients, which must not link server code." }
        ael.Forbid(ref.component("harness_api")) { reason = "The protocol crate is linked into clients, which must not link server code." }
        ael.Forbid(ref.component("vcs")) { reason = "The protocol crate is linked into clients, which must not link server code." }
        ael.Forbid(ref.component("server")) { reason = "The protocol is below both ends." }
        ael.Forbid(ref.component("client")) { reason = "The protocol is below both ends." }
        ael.Forbid(ref.component("tui")) { reason = "The protocol is below both ends." }
        ael.Forbid(ref.component("harness_claude")) { reason = "The protocol crate is linked into clients, which must not link server code." }
        ael.Forbid(ref.component("harness_codex")) { reason = "The protocol crate is linked into clients, which must not link server code." }
        ael.Forbid(ref.component("harness_acp")) { reason = "The protocol crate is linked into clients, which must not link server code." }
        ael.Forbid(ref.component("harness_pi")) { reason = "The protocol crate is linked into clients, which must not link server code." }
        ael.Forbid(ref.component("harness_bitloop")) { reason = "The protocol crate is linked into clients, which must not link server code." }
    ]
}

ael.Component("server") {
    title = "Server"
    statement = "Hosts the engine, listens on the local socket and optional TCP, authenticates connections, and fans events out to subscribed clients."
    parent = ref.component("workspace")
    runtime = "tokio_daemon_process"
    uses = [
        ael.Use(ref.component("engine")) { purpose = "Dispatches client commands and subscribes to committed events." }
        ael.Use(ref.component("protocol")) { via = [ref.interface("wire_protocol")] }
        ael.Use(ref.component("config")) { purpose = "Listener, pairing and path settings." }
        ael.Use(ref.component("domain")) { purpose = "Shared types." }
    ]
    implements = [ref.interface("agent_tools")]
    satisfies = [ref.requirement("multi_client_attach"), ref.requirement("remote_attach")]
    forbids = [
        ael.Forbid(ref.component("store")) { reason = "The server reads and writes thread data only through the engine, so every write takes the single-writer path." }
        ael.Forbid(ref.component("harness_claude")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("harness_codex")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("harness_acp")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("harness_pi")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("harness_bitloop")) { per = [ref.invariant("engine_is_harness_blind")] }
        ael.Forbid(ref.component("client")) { reason = "The two ends share only the protocol crate." }
        ael.Forbid(ref.component("tui")) { reason = "The two ends share only the protocol crate." }
    ]
}

ael.Component("client") {
    title = "Client runtime"
    statement = "Connects to a server over any transport, keeps a local mirror of subscribed state in sync, and sends commands. It has no user interface."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    uses = [
        ael.Use(ref.component("protocol")) { via = [ref.interface("wire_protocol")] }
        ael.Use(ref.component("domain")) { purpose = "Folds events into the mirror with the same reducers the server uses." }
        ael.Use(ref.component("config")) { purpose = "Host entries and paths." }
    ]
    satisfies = [ref.requirement("remote_attach")]
    preserves = [ref.invariant("clients_see_only_the_wire")]
    forbids = [
        ael.Forbid(ref.component("store")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("engine")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("vcs")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("harness_api")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("server")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("tui")) { reason = "The client runtime has no user interface, so a second front end can reuse it." }
        ael.Forbid(ref.component("harness_claude")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("harness_codex")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("harness_acp")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("harness_pi")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("harness_bitloop")) { per = [ref.invariant("clients_see_only_the_wire")] }
    ]
}

ael.Component("tui") {
    title = "Terminal UI"
    statement = "The ratatui application: a pure model, an update function, views, the keymap and command tables, and terminal and Rex integration."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    uses = [
        ael.Use(ref.component("client")) { purpose = "Reads the mirror and sends commands." }
        ael.Use(ref.component("domain")) { purpose = "Read-model types." }
        ael.Use(ref.component("config")) { purpose = "Keymap and UI settings." }
        ael.Use(ref.component("rex")) { purpose = "Optional program status, link opening, tab names, resume commands, new tabs and splits when Rex is detected." }
    ]
    satisfies = [
        ref.requirement("terminal_native_client")
        ref.requirement("any_terminal_rex_first")
        ref.requirement("usable_at_phone_width")
    ]
    preserves = [ref.invariant("clients_see_only_the_wire")]
    forbids = [
        ael.Forbid(ref.component("store")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("engine")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("vcs")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("harness_api")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("server")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("harness_claude")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("harness_codex")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("harness_acp")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("harness_pi")) { per = [ref.invariant("clients_see_only_the_wire")] }
        ael.Forbid(ref.component("harness_bitloop")) { per = [ref.invariant("clients_see_only_the_wire")] }
    ]
}

ael.Component("cli") {
    title = "botd binary"
    statement = "The `botd` and `bot` entry points. It parses arguments, wires adapters into the engine, and runs the server, the bridge, the TUI or a management subcommand. botmemd is a separate entry point with its own component."
    parent = ref.component("workspace")
    runtime = "process_entry_point"
    uses = [
        ael.Use(ref.component("server")) { purpose = "`botd`, the auto-started local server and the installed user service." }
        ael.Use(ref.component("engine")) { purpose = "Constructs the engine with the adapter set." }
        ael.Use(ref.component("harness_claude")) { purpose = "The only place adapters are named and registered." }
        ael.Use(ref.component("harness_codex")) { purpose = "The only place adapters are named and registered." }
        ael.Use(ref.component("harness_acp")) { purpose = "The only place adapters are named and registered." }
        ael.Use(ref.component("harness_pi")) { purpose = "The only place adapters are named and registered." }
        ael.Use(ref.component("harness_bitloop")) { purpose = "The only place adapters are named and registered." }
        ael.Use(ref.component("store")) { purpose = "Opens the database for the server and for offline maintenance subcommands: `bot backup` and `bot restore` dump and load it, and `botd status` asks it for its version and size." }
        ael.Use(ref.component("tui")) { purpose = "The default command." }
        ael.Use(ref.component("client")) { purpose = "`bot bridge` and scripted subcommands." }
        ael.Use(ref.component("config")) { purpose = "`bot config` subcommands and startup." }
        ael.Use(ref.component("botmemd")) { purpose = "The `botmemd` entry point, its user service, and `botd status` asking whether it answers on its socket." }
        ael.Use(ref.component("memory")) { purpose = "`bot memory check`, which speaks the memory protocol to a memory server itself to check it." }
        ael.Use(ref.component("memory_server_package")) { purpose = "Only in tests: a small memory server built on the package, for `bot memory check` to check." }
    ]
}

ael.Component("memory") {
    title = "Bot memory"
    statement = "A client of Priming and the memory protocol. It asks the configured memory server for a bot's priming before a turn, records the turn after it, and carries curation calls for `bot memory`. It knows the protocols, not any one server, and has no code that is specific to botmemd."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    uses = [
        ael.Use(ref.component("domain")) { purpose = "Bot, thread and turn identifiers." }
        ael.Use(ref.component("memory_server")) { purpose = "The prime and remember calls and the memory protocol's curation calls, over HTTP to the address the user configured: botmemd's socket by default." }
    ]
    satisfies = [ref.requirement("bots_remember"), ref.requirement("see_and_fix_memory")]
    preserves = [ref.invariant("memory_never_blocks_a_turn"), ref.invariant("botd_knows_memory_only_by_protocol")]
    forbids = [
        ael.Forbid(ref.component("store")) { reason = "Memory lives in the memory server. The engine records what botd did." }
        ael.Forbid(ref.component("engine")) { reason = "The engine calls memory, never the reverse." }
        ael.Forbid(ref.component("server")) { reason = "Memory has no knowledge of clients." }
        ael.Forbid(ref.component("client")) { reason = "Memory has no knowledge of clients." }
        ael.Forbid(ref.component("tui")) { reason = "Memory has no knowledge of clients." }
        ael.Forbid(ref.component("protocol")) { reason = "Memory has no knowledge of clients." }
        ael.Forbid(ref.component("harness_api")) { reason = "Memory knows nothing about harnesses." }
        ael.Forbid(ref.component("harness_claude")) { reason = "Memory knows nothing about harnesses." }
        ael.Forbid(ref.component("harness_codex")) { reason = "Memory knows nothing about harnesses." }
        ael.Forbid(ref.component("harness_acp")) { reason = "Memory knows nothing about harnesses." }
        ael.Forbid(ref.component("harness_pi")) { reason = "Memory knows nothing about harnesses." }
        ael.Forbid(ref.component("harness_bitloop")) { reason = "Memory knows nothing about harnesses." }
    ]
}

ael.Component("docs_site") {
    title = "Documentation site"
    statement = "The project's documentation in `docs/`. Its configuration, keymap and command reference pages are generated from the binary so they cannot drift from the code."
    runtime = "static_site"
}

# ---- External components ----------------------------------------------------

ael.Component("claude_cli") {
    title = "Claude Code CLI"
    statement = "Anthropic's Claude Code executable, installed and signed in by the user."
    external = True
    runtime = "subprocess_cli"
}

ael.Component("codex_cli") {
    title = "Codex CLI"
    statement = "OpenAI's Codex executable and its app-server mode, installed and signed in by the user."
    external = True
    runtime = "subprocess_cli"
}

ael.Component("acp_agent") {
    title = "ACP agent"
    statement = "An executable that speaks the Agent Client Protocol on its stdio, installed and signed in by the user: Mistral Vibe's `vibe-acp`, or any other agent the user configures."
    external = True
    runtime = "subprocess_cli"
}

ael.Component("pi_cli") {
    title = "pi"
    statement = "The pi coding agent's executable and its RPC mode, installed by the user and signed in with pi's own flow or an API key."
    external = True
    runtime = "subprocess_cli"
}

ael.Component("model_api") {
    title = "Model API"
    statement = "A chat completions API the user configured as a `bitloop` profile's provider: Mistral's at `https://api.mistral.ai/v1`, or an OpenAI-compatible server such as Ollama, LM Studio or vLLM. It takes the user's API key, or none for a local server."
    external = True
    runtime = "local_http_service"
}

ael.Component("postgres") {
    title = "PostgreSQL"
    statement = "PostgreSQL 16 or newer, installed by the user or by the Homebrew formula. By default botd runs `initdb` once and then starts the server itself as a child process, listening only on a Unix socket in botd's runtime directory, started before the engine and stopped after it. `pg_dump` and `pg_restore` from the same installation back it up and restore it. With `store.database` set to a URL, the user runs the server."
    external = True
    runtime = "subprocess_cli"
}

ael.Component("git_cli") {
    title = "git"
    statement = "The user's git executable."
    external = True
    runtime = "subprocess_cli"
}

ael.Component("memory_server") {
    title = "Memory server"
    statement = "Any memory server that speaks Priming and the memory protocol, run by the user on their machine or on a host they choose: botmemd by default, or another."
    external = True
    runtime = "local_http_service"
    implements = [ref.interface("memory_protocol")]
}

ael.Interface("memory_protocol") {
    title = "Memory protocol"
    statement = "HTTP with JSON bodies. On an owner-only Unix socket a request names its agent in the `Memory-Agent` header and needs no token. Over TCP it carries a bearer token per agent, and must use HTTPS unless the address is loopback. `POST /v1/prime` takes and answers Priming's request and answer. `POST /v1/memories` is Priming's `remember`. The curation calls list, read, edit, pin, unpin and forget a mind's memories, and export and import them as a folder of Markdown files with front matter. A server says which calls it supports at `GET /v1/capabilities`, so a client hides what a server lacks."
    mechanism = "wire"
    compatibility = "Calls and fields are only added to. A client ignores fields it does not know."
}

ael.Component("botmemd") {
    title = "botmemd"
    statement = "The memory daemon that ships with botd. One person and their bots on one machine. It keeps each memory as a Markdown file with front matter, one folder per mind, fills Priming's three layers by stated rules, and serves the memory protocol on `$XDG_RUNTIME_DIR/botd/memory.sock`, owner-only like botd's own socket. Its settings are the `[botmemd]` table of botd's `config.toml`, described by the same schema. It accepts any `channel_id` and records it on each memory, but serves one reader, so it keeps no channel membership; its docs list the Priming rules that only matter with more than one reader."
    parent = ref.component("workspace")
    runtime = "process_entry_point"
    implements = [ref.interface("memory_protocol")]
    uses = [
        ael.Use(ref.component("config")) { purpose = "Its settings from the `[botmemd]` table and its paths from the XDG layout." }
        ael.Use(ref.component("memory_server_package")) { purpose = "The protocol's types, Priming's bookkeeping and the socket it serves on. botmemd supplies the layers and keeps the files." }
    ]
    satisfies = [ref.requirement("memory_works_out_of_the_box"), ref.requirement("see_and_fix_memory")]
    preserves = [ref.invariant("memory_files_are_the_record")]
    forbids = [
        ael.Forbid(ref.component("engine")) { reason = "botmemd is one memory server among many. It knows botd only through the protocol." }
        ael.Forbid(ref.component("store")) { reason = "Memories live in botmemd's own files, never in botd's database." }
        ael.Forbid(ref.component("server")) { reason = "botmemd is one memory server among many. It knows botd only through the protocol." }
        ael.Forbid(ref.component("memory")) { reason = "The client must not share code with one server, or the protocol stops being the boundary." }
    ]
}

ael.Component("memory_server_package") {
    title = "Memory server package"
    statement = "`botd-memory-server`, the Rust package for writing a memory server, which botmemd is built on. It owns the memory protocol's requests, memory object and errors, and Priming's bookkeeping: the memory block, token estimate, refs, context hash, decision id and answer. It serves the protocol on an owner-only Unix socket: it reads the `Memory-Agent` header, checks each body before a server sees it, keeps an agent to its own mind and the person's, and answers `GET /v1/capabilities` from the curation calls the server says it offers, with `501` for the rest. A server supplies the memories for each layer and stores what it is told; how it chooses them is its own."
    parent = ref.component("workspace")
    runtime = "in_process_rust_crate"
    implements = [ref.interface("memory_protocol")]
    satisfies = [ref.requirement("open_protocol")]
    forbids = [
        ael.Forbid(ref.component("engine")) { reason = "A memory server knows botd only through the protocol." }
        ael.Forbid(ref.component("store")) { reason = "A memory server keeps its memories itself, never in botd's database." }
        ael.Forbid(ref.component("server")) { reason = "A memory server knows botd only through the protocol." }
        ael.Forbid(ref.component("memory")) { reason = "The client must not share code with the servers, or the protocol stops being the boundary." }
        ael.Forbid(ref.component("botmemd")) { reason = "The package is what every server builds on. botmemd's policy stays in botmemd." }
    ]
}

ael.Invariant("memory_files_are_the_record") {
    title = "botmemd's files are the record"
    statement = "Every memory botmemd keeps is a Markdown file under `$XDG_DATA_HOME/botd/memory/minds/<mind>/`, which a person can read, edit and back up. Its log of primings, one line per decision id, is under `$XDG_STATE_HOME/botd/memory/`. Its search index and citation counts under `$XDG_CACHE_HOME/botd/memory/` are derived from the files (citations from the `cited` refs in episodes' front matter), and are rebuilt when missing, out of date, or older than a file. An edit made by hand to a file is what the next priming sees."
    rationale = "The user wants it open and obvious where everything is. Plain files also make memory portable to another server."
    category = "consistency"
    scope = [ref.component("botmemd")]
}

ael.Invariant("botd_knows_memory_only_by_protocol") {
    title = "botd knows memory only by protocol"
    statement = "Nothing in botd outside the `memory.server` default names botmemd. Replacing botmemd with another server that speaks the memory protocol needs no change to botd."
    rationale = "Swapping memory systems is the point of shipping one behind a protocol."
    category = "consistency"
    scope = [ref.component("memory"), ref.component("engine")]
}

ael.Component("rex") {
    title = "Rex terminal"
    statement = "The Rex terminal and its phone app, reached through escape sequences and the rex executable when present."
    external = True
    runtime = "host_terminal"
}

# ---- Decisions --------------------------------------------------------------

ael.Decision("ship_botmemd_beside_botd") {
    title = "Ship a memory daemon of our own, beside botd"
    statement = "botd ships botmemd, a separate process with its own user service, and points `memory.server` at it. It is deliberately simple: plain files, a full-text index, and weights by citation and age. Other servers stay first-class replacements through the same protocols."
    rationale = "Memory is the first thing a bot needs. Requiring the user to install and run another project first makes memory optional in practice, and a separate process keeps botd itself free of a memory store."
    rejected_alternatives = {
        require_another_server = "Memory would be missing for anyone who has not set another memory server up."
        memory_store_inside_botd = "Ties every bot to one implementation and hides memory inside botd's database."
        opaque_database_only = "Users could not read or fix what a bot remembers without the server running."
    }
    motivated_by = [ref.requirement("memory_works_out_of_the_box"), ref.requirement("bots_remember")]
    governs = [ref.component("botmemd"), ref.component("memory")]
}

ael.Decision("protocols_first") {
    title = "Protocols first, implementation second"
    statement = "botd is defined by its open protocols. The server, the TUI and the command line in this repository are one implementation of them. A change that a front end or another server could observe is a protocol change first: it is written into the specification, with its validation cases, before or with the code."
    rationale = "Owen frames botd as a backing daemon for bots that anybody can attach to, on which other daemons, harnesses and front ends build. That only works if the protocols, not this code, are the shared ground."
    rejected_alternatives = {
        implementation_is_the_spec = "Other servers would have to copy botd's behavior by reading its code, and every refactor could break them."
        private_protocol_with_public_clients = "Allows other front ends but no other servers, so the ecosystem has one daemon."
    }
    motivated_by = [ref.requirement("open_protocol")]
    governs = [ref.component("protocol"), ref.interface("wire_protocol"), ref.interface("agent_tools")]
}

ael.Decision("server_and_clients") {
    title = "A server and separate clients"
    statement = "State lives in a server process. The TUI is a client of it even on the same machine, and starts a local server when none is running."
    rationale = "The user hosts botd on a home machine and attaches from several places. One code path for local and remote keeps them from diverging, and auto-start keeps the single-machine case one command."
    rejected_alternatives = {
        single_process_tui = "Agents would stop when the terminal closed, and a second device could not attach."
        optional_embedded_engine = "Two ways to reach the engine means every feature is tested twice and local-only shortcuts creep in."
    }
    motivated_by = [
        ref.requirement("server_outlives_clients")
        ref.requirement("multi_client_attach")
        ref.requirement("remote_attach")
    ]
    governs = [ref.component("server"), ref.component("client"), ref.component("tui"), ref.component("cli")]
}

ael.Decision("engine_is_a_library") {
    title = "The engine is a library below the server"
    statement = "The engine exposes commands, queries and an event subscription as a Rust API and knows nothing about connections, framing or authentication."
    rationale = "Scheduled tasks, workflows and tests drive the engine with no client attached. Keeping transport out lets them use the same entry point a client command uses."
    rejected_alternatives = {
        engine_handles_wire_messages = "Would make every internal caller build wire messages and would tie stored behavior to protocol versions."
    }
    motivated_by = [ref.requirement("orchestration_beyond_chat")]
    governs = [ref.component("engine"), ref.component("server")]
}

ael.Decision("pure_domain_core") {
    title = "Pure domain core"
    statement = "The domain crate has no I/O, no async runtime and no dependency on any other botd crate. State changes are functions from state and event to state."
    rationale = "The server and the client fold the same events with the same reducers, so a client mirror cannot disagree with the server by construction. Pure reducers are also testable without a database or a harness."
    rejected_alternatives = {
        separate_client_view_models = "Two implementations of how an event changes a thread drift apart, and the drift shows up as a client that disagrees with the server."
    }
    motivated_by = [ref.requirement("multi_client_attach")]
    governs = [ref.component("domain"), ref.component("client"), ref.component("store")]
}

ael.Decision("stored_format_is_not_the_wire_format") {
    title = "Stored format and wire format evolve apart"
    statement = "Stored events and wire messages are separate versioned formats that share domain types but not each other's envelopes."
    rationale = "The store must read every event ever written. The wire only has to agree between two live programs. Coupling them would force a data migration for every protocol change."
    rejected_alternatives = {
        ship_stored_rows_to_clients = "Any schema migration would become a protocol break, and clients would see internal bookkeeping."
    }
    governs = [ref.component("store"), ref.component("protocol")]
}

ael.Decision("adapters_registered_only_in_cli") {
    title = "Adapters are named in one place"
    statement = "Concrete harness adapters are constructed and registered only in the binary crate. Every other crate sees them through the adapter interface."
    rationale = "The import boundary makes a harness-name branch in the engine a build-time check failure instead of a review finding."
    rejected_alternatives = {
        dynamic_plugin_loading = "A stable ABI for out-of-tree adapters is a large commitment with no user for it yet."
        engine_depends_on_adapters = "Lets harness-specific cases leak into orchestration, which is how every harness ends up needing core changes."
    }
    motivated_by = [ref.requirement("harness_neutral_core"), ref.invariant("engine_is_harness_blind")]
    governs = [ref.component("cli"), ref.component("engine"), ref.component("harness_api")]
}

ael.Decision("config_file_is_the_source") {
    title = "The config file is the only source of settings"
    statement = "Every setting lives in TOML under the XDG config directory. The settings screen and `bot config set` edit that file in place and keep its comments. No setting is stored in the database."
    rationale = "The user wants the full configuration visible in one standard place. A second store of settings makes the file a partial truth and makes two servers with the same file behave differently."
    rejected_alternatives = {
        settings_in_database = "Hides state from the user, cannot be versioned in dotfiles, and needs its own sync between file and database."
        read_only_config_file = "Would make the settings screen unable to persist anything, or push its changes into a second hidden file."
        json_or_yaml = "JSON has no comments. YAML's implicit typing turns version strings and `no` into surprises."
    }
    motivated_by = [ref.requirement("xdg_config_and_storage")]
    governs = [ref.component("config")]
}

ael.Decision("no_telemetry_no_relay") {
    title = "No telemetry and no hosted relay"
    statement = "botd ships no analytics, crash reporting, update check or relay service."
    rationale = "The user wants a tool that talks only to what they configured. Remote access is solved with SSH, Rex, a LAN or a tailnet the user already runs."
    rejected_alternatives = {
        hosted_relay = "Needs infrastructure someone must run and trust, and an account system."
        opt_out_telemetry = "Any default-on reporting breaks the promise that the config file describes all network activity."
    }
    motivated_by = [ref.invariant("no_unsolicited_egress")]
    governs = [ref.component("workspace")]
}

# ---- Bindings ---------------------------------------------------------------
# Each crate under crates/ is owned by the component it implements.

impl.Bind(ref.component("domain")) {
    owns = [impl.glob("crates/botd-domain/**")]
    code = [
        impl.symbol("ThreadStream::decide", purpose = "Decides events for a client command against one thread stream.")
        impl.symbol("ThreadStream::decide_engine", purpose = "Decides events for a harness fact, a settle or a recovery. No variant answers a request.")
        impl.symbol("ThreadStream::apply", purpose = "The thread reducer the store, the engine and client mirrors share.")
        impl.symbol("ReadModel::apply", purpose = "Folds recorded events of every stream in sequence order and reports duplicates, gaps and events a reducer ignores.")
        impl.symbol("Event::decode", purpose = "Reads every stored payload version back, upcasting old shapes.")
    ]
}

impl.Bind(ref.component("engine").state("thread_run")) {
    verified_by = [impl.file("crates/botd-domain/tests/properties.rs", purpose = "Property tests: every phase change is a spec edge, every turn settles exactly once and stays settled, and any event sequence keeps the indexes and open lists consistent.")]
}

impl.Bind(ref.interface("event_log_format")) {
    verified_by = [
        impl.file("crates/botd-domain/tests/stored_format.rs", purpose = "Pins the JSON payload of every event variant, every nested enum variant and every rejection a command receipt keeps, and decodes the golden files. Does not cover the PostgreSQL schema.")
        impl.symbol("schema_matches_the_golden_file", file = "crates/botd-store/tests/format.rs", purpose = "Pins the PostgreSQL schema, as the catalog reports it, and the schema, read-model and event schema versions in meta.")
        impl.symbol("a_newer_database_is_refused_and_left_unchanged", file = "crates/botd-store/tests/format.rs", purpose = "A database with a newer schema, read-model or event version fails to open with NewerDatabase and is not changed.")
        impl.symbol("concurrent_opens_of_an_empty_database_all_succeed", file = "crates/botd-store/tests/format.rs", purpose = "Six opens of an empty database at once all succeed, and leave one log id, the current schema and the write lock's table.")
        impl.symbol("an_open_makes_the_write_lock_a_database_lacks", file = "crates/botd-store/tests/format.rs", purpose = "A database without the write lock's table, as an earlier build left it, gets one at the next open, and PUBLIC holds no privilege on it.")
    ]
}

impl.Bind(ref.component("config")) {
    owns = [impl.glob("crates/botd-config/**")]
}

# The docs site builds docs/ into botd.sh with Blume, an Astro-based docs framework.
impl.Bind(ref.component("docs_site")) {
    owns = [impl.glob("site/**")]
}

impl.Bind(ref.component("store")) {
    owns = [impl.glob("crates/botd-store/**")]
    code = [
        impl.symbol("Store::commit", purpose = "Checks the receipt and the stream version inside one write transaction, folds the batch with the domain reducer and refuses an ignored event, then writes the events, receipt, read-model rows and pending effects, and removes the effect the command carries out.")
        impl.symbol("Store::rebuild", purpose = "Drops every rm_ table and replays the log stream by stream through the domain reducers, in one transaction.")
        impl.symbol("Store::open", purpose = "Connects to a PostgreSQL target, sets synchronous_commit from the durability, refuses a newer database, runs migrations under the write lock, making the write lock's table first when the database has none, with the log id stamped in the first, and rebuilds when read models are behind.")
        impl.symbol("Store::commit_group", purpose = "Commits several batches in one transaction and one flush, each in its own savepoint so a refused batch leaves no trace and the others still commit.")
        impl.symbol("Reader", purpose = "Bounded reads from one read transaction: events after a sequence, a stream's events, stream state, receipts, pending effects and the read models.")
        impl.symbol("ReadHandle", purpose = "A read-only connection that runs no migration, so snapshot reads do not queue behind the writer's flushes. Each read fails with ErrorKind::Replaced once the snapshot holds another log id.")
    ]
}

impl.Bind(ref.component("store").operation("commit")) {
    code = [impl.symbol("Store::commit"), impl.symbol("Store::commit_group")]
    verified_by = [
        impl.symbol("a_group_commits_each_batch_on_its_own", file = "crates/botd-store/tests/commit.rs", purpose = "One group mixes accepted batches, two on the same stream, a duplicate, and batches refused for a stale version, an ignored event, a taken effect id and a command id used on another stream; each refused batch leaves no trace and the rest commit.")
        impl.symbol("a_command_id_used_on_another_stream_is_refused", file = "crates/botd-store/tests/commit.rs", purpose = "An accepted or rejected receipt reused on another stream is CommandIdTaken and writes nothing.")
    ]
}

impl.Bind(ref.component("store").operation("read")) {
    code = [impl.symbol("Store::read"), impl.symbol("ReadHandle::read"), impl.symbol("Reader")]
    verified_by = [impl.symbol("each_read_is_one_snapshot_while_commits_land", file = "crates/botd-store/tests/read_handle.rs", purpose = "A read-only handle reads while another thread commits, and every read's read model agrees with the last event of the same snapshot.")]
}

impl.Bind(ref.invariant("commands_are_idempotent")) {
    verified_by = [
        impl.symbol("duplicate_accepted_command_writes_nothing_and_returns_first_outcome", file = "crates/botd-store/tests/commit.rs", purpose = "The store's part: a retried command id writes nothing and returns the first acceptance, also after a reopen. Dispatch and the wire are not covered here.")
        impl.symbol("duplicate_rejected_command_returns_the_same_rejection", file = "crates/botd-store/tests/commit.rs", purpose = "The store's part: a retried command id returns the first rejection even when the command would now be accepted.")
    ]
}

impl.Bind(ref.component("store").operation("migrate_and_rebuild")) {
    code = [impl.symbol("Store::open"), impl.symbol("Store::rebuild")]
}

impl.Bind(ref.component("store").config("durability")) {
    code = [impl.symbol("Durability")]
    verified_by = [impl.symbol("durability_sets_synchronous_commit", file = "crates/botd-store/tests/format.rs", purpose = "Reads back synchronous_commit and the lock timeout for each value and for the default.")]
}

impl.Bind(ref.invariant("events_and_read_models_commit_together")) {
    verified_by = [impl.symbol("killing_during_commits_never_leaves_a_partial_batch", file = "crates/botd-store/tests/crash.rs", purpose = "SIGKILLs a child process at random points while it commits single batches and groups of batches, each group with one batch refused before it writes and one refused after it wrote, and checks on disk that every receipt, its events, its read-model rows and its pending effects are all present or all absent. Notifying subscribers after commit is the engine's part and is not covered here.")]
}

impl.Bind(ref.invariant("read_models_are_rebuildable")) {
    verified_by = [impl.file("crates/botd-store/tests/rebuild.rs", purpose = "A property test commits random command scripts over several streams, then rebuilds and compares every read-model table value by value; opening with stale read models rebuilds them.")]
}

impl.Bind(ref.invariant("log_is_append_only")) {
    verified_by = [
        impl.symbol("the_log_cannot_be_rewritten", file = "crates/botd-store/tests/format.rs", purpose = "Updating, deleting or truncating an event or a receipt aborts.")
        impl.symbol("concurrent_handles_on_different_streams_wait_for_each_other", file = "crates/botd-store/tests/commit.rs", purpose = "Four handles commit at once and the sequences are gap-free.")
        impl.symbol("killing_during_commits_never_leaves_a_partial_batch", file = "crates/botd-store/tests/crash.rs", purpose = "Sequences stay gap-free and stream versions contiguous across crashes.")
    ]
}

impl.Bind(ref.component("store").state("steps")) {
    code = [
        impl.symbol("STEPS_MIGRATION", file = "crates/botd-store/src/schema.rs", purpose = "Migration 2: the append-only steps table with its shape checks, the activity view over steps and events, and the spans view over start and end rows.")
        impl.symbol("PreparedStep", purpose = "A step with its secrets redacted and its body encoded, which only a Recorder makes, so no step reaches a queue or a batch unredacted.")
        impl.symbol("StepSink", purpose = "Where a step body goes: in its row, or in the attachments folder by content hash when it is over store.inline_limit.")
    ]
    verified_by = [
        impl.symbol("a_database_at_schema_1_is_migrated_to_the_steps_table", file = "crates/botd-store/tests/activity.rs", purpose = "A schema 1 database with events opens, gains the steps table and views, and keeps its events.")
        impl.symbol("a_step_cannot_be_rewritten_or_removed", file = "crates/botd-store/tests/activity.rs", purpose = "Updating, deleting or truncating a step aborts.")
        impl.symbol("the_table_refuses_rows_that_break_its_shape", file = "crates/botd-store/tests/activity.rs", purpose = "A step whose id is not a version 7 UUID, whose phase and span disagree, or that holds a body and an attachment is refused.")
        impl.symbol("the_activity_view_lists_steps_and_events_as_one_log", file = "crates/botd-store/tests/activity.rs", purpose = "The activity view returns steps and events as event.<type> rows with the same columns, in time order.")
        impl.symbol("the_spans_view_pairs_starts_with_ends_and_shows_open_ones", file = "crates/botd-store/tests/activity.rs", purpose = "A span's start and end rows pair on the span id with a duration, and a span with no end is open.")
        impl.symbol("a_step_that_belongs_to_a_command_commits_and_rolls_back_with_it", file = "crates/botd-store/tests/activity.rs", purpose = "A batch's steps are written in the commit transaction and are gone when the commit is refused.")
        impl.symbol("a_turn_leaves_its_steps_in_the_order_it_took_them", file = "crates/botd-engine/tests/activity.rs", purpose = "A turn through the fake harness leaves the turn, reply, tool call, prompt, wait and session steps in order, with the span pairs and the ids of its thread and turn.")
    ]
}

impl.Bind(ref.component("store").operation("record_step")) {
    code = [
        impl.symbol("Recorder::record", purpose = "Redacts a step and queues it, and returns at once.")
        impl.symbol("Recorder::prepare", purpose = "Redacts and encodes a step for a batch to commit with its command.")
        impl.symbol("Recorder::record_prepared", purpose = "Queues a step prepared earlier. The writer skips an id already in the table.")
        impl.symbol("Recorder", purpose = "The bounded queue and its one writer thread, which inserts in batches with ON CONFLICT DO NOTHING in a transaction that holds the write lock, and drops the oldest unwritten steps when the queue is full.")
        impl.symbol("Redactor", purpose = "Replaces every secret value, in its plain and its JSON-escaped form, in a step's summary, body strings and body keys.")
    ]
    verified_by = [
        impl.symbol("a_step_written_twice_leaves_one_row", file = "crates/botd-store/tests/activity.rs", purpose = "The same prepared step queued three times, across a flush, leaves one row.")
        impl.symbol("the_kinds_of_step_are_the_ones_the_docs_list", file = "crates/botd-domain/src/activity.rs", purpose = "A step's kind is one of StepKind, and the Kinds table of the activity log page lists exactly those.")
        impl.symbol("recording_does_not_wait_for_a_stalled_writer", file = "crates/botd-store/tests/activity.rs", purpose = "With the writer held on a lock, two thousand steps are recorded within seconds, and all of them are written once it is released.")
        impl.symbol("the_recorder_writes_a_body_file_only_with_the_write_lock", file = "crates/botd-store/tests/log.rs", purpose = "While another writer holds the write lock, the recorder has written no body file and no row. Once it has the lock it writes the file and the row that links it, so a prune never runs between the two.")
        impl.symbol("a_memory_call_is_a_span_for_the_bot", file = "crates/botd-engine/tests/activity.rs", purpose = "A curation call the engine makes through the memory client is a start and an end step for its bot.")
    ]
}

impl.Bind(ref.invariant("recording_never_blocks_a_turn")) {
    verified_by = [
        impl.symbol("recording_does_not_wait_for_a_stalled_writer", file = "crates/botd-store/tests/activity.rs", purpose = "Recording returns at once while the writer is stalled.")
        impl.symbol("a_full_queue_drops_the_oldest_steps_and_writes_log_dropped", file = "crates/botd-store/tests/activity.rs", purpose = "An overflowing queue keeps the newest steps, drops the oldest, and a log.dropped step records how many.")
        impl.symbol("a_flood_of_large_bodies_is_held_to_the_byte_bound", file = "crates/botd-store/tests/activity.rs", purpose = "The queue is bounded in bytes as well as in steps.")
        impl.symbol("a_step_the_database_refuses_does_not_fail_the_command", file = "crates/botd-store/tests/activity.rs", purpose = "A step the table refuses is dropped and its command still commits.")
        impl.symbol("the_writer_reconnects_after_its_connection_is_cut", file = "crates/botd-store/tests/activity.rs", purpose = "The writer connects again after its connection is cut, and nothing queued is lost.")
        impl.symbol("a_body_that_cannot_be_attached_is_lost_and_never_fails_the_command", file = "crates/botd-store/tests/activity.rs", purpose = "A body whose attachment file cannot be written is marked lost in its row, on the writer's path and in a command's commit, and neither fails.")
    ]
}

impl.Bind(ref.invariant("secrets_stay_out_of_the_record")) {
    verified_by = [
        impl.file("crates/botd-store/src/redact.rs", purpose = "Unit tests of the redaction function: overlapping secrets, JSON escaping, nesting, keys, typed values, and a secret added later.")
        impl.symbol("a_secret_never_reaches_the_table_by_either_path", file = "crates/botd-store/tests/activity.rs", purpose = "A secret is absent from the table whether the step went through the queue or a batch.")
        impl.symbol("a_secret_is_kept_out_of_every_step", file = "crates/botd-engine/tests/activity.rs", purpose = "A secret typed in a prompt appears in no step the turn leaves.")
        impl.symbol("a_secret_a_harness_prints_never_reaches_the_event_log", file = "crates/botd-engine/tests/activity.rs", purpose = "A secret a harness prints in a reply, a command and its output is in no event, no step and no state the turn leaves.")
        impl.symbol("the_values_the_credential_keys_lead_to_are_secrets", file = "crates/botd-server/src/live.rs", purpose = "The values of the env table, of the variables inherit_env passes through and of the files env_files names are the secrets the engine is started with.")
    ]
    unverified = [
        impl.Gap { reason = "A message a user types is stored in the event log as typed, since it is also what the harness is sent, and the streaming deltas published to subscribers are not redacted, since they are never stored. Thread and device tokens do not exist yet, so nothing adds them to the redactor: whoever mints one adds it to ActivityConfig::secrets. A memory server's bot tokens are not added." }
    ]
}

impl.Bind(ref.component("store").config("inline_limit")) {
    code = [
        impl.symbol("StepSink::set_inline_limit", purpose = "Sets the largest step body kept in its row, for the writer and the commit path alike.")
        impl.symbol("LiveKeys::apply", file = "crates/botd-server/src/live.rs", purpose = "Applies the live keys of a configuration loaded again, which today is store.inline_limit.")
        impl.symbol("follow", file = "crates/botd/src/reload.rs", purpose = "Loads the configuration again each time the content of config.toml differs from the content the server loaded or last saw, and hands it to the server.")
        impl.symbol("follow", file = "crates/botd-server/src/watch.rs", purpose = "The one watch on a file's or a directory's content, shared by config.toml and the bot files, that calls back each time the content differs from what was seen.")
    ]
    verified_by = [
        impl.symbol("a_body_over_the_inline_limit_goes_to_an_attachment", file = "crates/botd-store/tests/activity.rs", purpose = "A body over the limit is written to the attachments folder by content hash and the row links it; one under it stays in the row; a changed limit applies to the next step.")
        impl.symbol("a_body_over_the_inline_limit_is_an_attachment", file = "crates/botd-engine/tests/activity.rs", purpose = "A large tool output of a real turn is an attachment and reads back whole.")
        impl.symbol("the_inline_limit_is_a_size_with_a_unit", file = "crates/botd-config/tests/load.rs", purpose = "The key defaults to 64KiB, takes B, KiB, MiB and GiB, and refuses a bare number, another spelling and a value past 1GiB.")
        impl.symbol("a_reloaded_inline_limit_applies_to_the_next_step", file = "crates/botd-server/tests/wire.rs", purpose = "A running server's step bodies follow a reloaded store.inline_limit.")
        impl.symbol("a_changed_file_is_applied_and_a_bad_one_is_not", file = "crates/botd/src/reload.rs", purpose = "A changed config.toml is applied, one that does not load applies nothing, and the watch goes on.")
        impl.symbol("a_change_made_after_the_stamp_was_taken_is_seen", file = "crates/botd-server/src/watch.rs", purpose = "A change made after the file was stamped and before the watch began is seen by the watch's first look.")
        impl.symbol("a_rewrite_with_the_same_size_and_time_is_a_change", file = "crates/botd-server/src/watch.rs", purpose = "A rewrite that keeps the file's length and restores its modification time is a change, because the content is what is compared.")
        impl.symbol("a_reloaded_default_model_reaches_the_bots_that_take_it", file = "crates/botd-server/tests/wire.rs", purpose = "A configuration loaded again moves the standing thread of a bot whose file names no model to the new default, and changes what describe_server answers, with no change to a file.")
    ]
}

impl.Bind(ref.component("store").operation("query_activity")) {
    code = [
        impl.symbol("LogReader::query", purpose = "Answers a filter, a show or a SQL statement as a viewer, in one read-only transaction that is always rolled back, with a statement timeout and a row limit. The user's runs as the owner. An agent's runs as its reader role, by SET LOCAL ROLE on a login that holds no table privilege. Nothing it can lock holds up a writer: the writers lock a table no reader role may lock.")
        impl.symbol("Plan::of", file = "crates/botd-store/src/log/plan.rs", purpose = "Turns a typed question into SQL and parameters with no database in reach: a time is already an ActivityBound and a cursor an ActivityCursor, and a limit is checked once.")
        impl.symbol("LogReader::open", purpose = "Makes the roles the readers use and the login their questions run on, and keeps the login's password in meta.")
        impl.symbol("READERS_MIGRATION", file = "crates/botd-store/src/schema.rs", purpose = "Migration 3: row-level security on events and steps by the ids a role reaches, the functions that make a reader role for a bot or a session and replace what a bot reaches with the list it is given, the write order of rows, and the prune function that queues the body files the deleted steps linked.")
        impl.symbol("HARDENING", file = "crates/botd-store/src/schema.rs", purpose = "The revoke from PUBLIC of the functions that make roles and prune, and of the advisory lock functions, run on every open of the store, when the log's login is made, and after a restore, so a database that lost its privileges to pg_restore --no-acl has them again.")
    ]
    verified_by = [
        impl.symbol("filters_narrow_rows", file = "crates/botd-store/tests/log.rs", purpose = "Bot, session, thread, task and kind patterns narrow a listing.")
        impl.symbol("filters_narrow_rows_by_text_and_time", file = "crates/botd-store/tests/log.rs", purpose = "Text, since and until, as a duration, a date and an instant.")
        impl.symbol("a_listing_pages_by_cursor_in_either_order", file = "crates/botd-store/tests/log.rs", purpose = "A cursor continues a listing without a repeat or a gap, oldest first or newest first.")
        impl.symbol("spans_pair_starts_with_ends_and_open_ones_are_listed", file = "crates/botd-store/tests/log.rs", purpose = "Spans carry their durations, and open lists those with no end.")
        impl.symbol("show_finds_a_row_or_a_span_by_the_end_of_its_id", file = "crates/botd-store/tests/log.rs", purpose = "A row or span is found by eight or more hex digits of the end of its id, and an ambiguous or unknown one is refused.")
        impl.symbol("a_statement_that_writes_is_refused_for_the_user_too", file = "crates/botd-store/tests/log.rs", purpose = "The user's statements run read-only, and a write fails with NotReadOnly.")
        impl.symbol("a_statement_that_runs_too_long_is_cancelled", file = "crates/botd-store/tests/log.rs", purpose = "A statement past the timeout fails with TimedOut for the user, a bot and a session.")
        impl.symbol("a_statement_returns_at_most_its_row_limit", file = "crates/botd-store/tests/log.rs", purpose = "A statement returns at most its row limit and says it was cut.")
        impl.symbol("each_field_adds_a_condition_and_a_parameter_in_order", file = "crates/botd-store/src/log/plan.rs", purpose = "Each field of a filter becomes one condition and one parameter, in order, as the planner writes them, and the SQL is read without a database.")
        impl.symbol("a_cursor_continues_past_its_row_in_the_direction_of_the_order", file = "crates/botd-store/src/log/plan.rs", purpose = "A cursor compares the time and the id of its row in the direction of the order, going by the time the step happened or the time it was written.")
        impl.symbol("a_reader_of_a_large_log_is_as_quick_as_an_index_allows", file = "crates/botd-store/tests/log.rs", purpose = "On 100 thousand events and 300 thousand steps an agent's newest page, a filtered page and a follower's poll each answer in under a second, for a session, a bot, a quiet session and the user.")
        impl.symbol("a_follower_misses_no_row_that_commits_while_another_is_in_flight", file = "crates/botd-store/tests/log.rs", purpose = "While the engine's commit is in flight, a step the recorder queued waits for the write lock, so it is written after the engine's step, and a follower that went on from the last row it saw misses neither.")
        impl.symbol("a_step_written_late_is_found_by_when_it_was_written", file = "crates/botd-store/tests/log.rs", purpose = "A step stamped an hour before the last one and written after it is after the cursor when going by when it was written, and before it going by when it happened. Spans cannot go by it.")
    ]
}

impl.Bind(ref.invariant("activity_reads_are_scoped")) {
    verified_by = [
        impl.symbol("a_bot_reads_only_its_own_rows", file = "crates/botd-store/tests/log.rs", purpose = "Two bots each read their own steps and no others. Bots have no threads yet, so none read an event.")
        impl.symbol("a_bot_also_reads_the_bots_it_oversees", file = "crates/botd-store/tests/log.rs", purpose = "A bot reads the bots of the oversee set it is given, and the set is data.")
        impl.symbol("a_bot_reaches_the_bots_it_oversees_and_not_the_bots_they_oversee", file = "crates/botd-store/tests/log.rs", purpose = "With alice over bob and bob over carol, alice reads bob and not carol, in either order the two sets were made, and bob reads carol and not alice.")
        impl.symbol("a_bot_reaches_exactly_the_list_it_asks_with", file = "crates/botd-store/tests/log.rs", purpose = "A bot asked again with a shorter list stops reading the bot that left it, and one asked with an empty list reads only itself.")
        impl.symbol("an_agent_cannot_take_an_advisory_lock", file = "crates/botd-store/tests/log.rs", purpose = "An agent's call of any of the eight advisory lock functions is refused.")
        impl.symbol("an_agent_holding_locks_does_not_hold_up_a_commit", file = "crates/botd-store/tests/log.rs", purpose = "With the right to take advisory locks given back, an agent holds the old write lock key and others, in every mode, for three seconds, and a commit and a second open of the database are not held up, nor by the session locks it keeps afterwards.")
        impl.symbol("a_reader_holds_no_privilege_that_could_lock_the_write_table", file = "crates/botd-store/tests/log.rs", purpose = "A session's role and a bot's role hold no privilege on the write lock's table, which every mode of LOCK TABLE needs, and cannot read it.")
        impl.symbol("a_session_reads_only_its_own_rows", file = "crates/botd-store/tests/log.rs", purpose = "Two sessions each read their own rows and no others.")
        impl.symbol("a_reader_cannot_leave_its_role_with_sql", file = "crates/botd-store/tests/log.rs", purpose = "RESET ROLE, SET ROLE to the owner or another reader, set_config on role, a COMMIT, a read-write transaction and a write leave the reader in its own rows.")
        impl.symbol("a_reader_sees_through_raw_sql_only_its_own_rows", file = "crates/botd-store/tests/log.rs", purpose = "A raw SELECT on steps, events, activity and spans, and on the closed tables, returns only the reader's rows.")
        impl.symbol("a_made_up_bot_gets_a_role_that_cannot_log_in", file = "crates/botd-store/tests/log.rs", purpose = "A role made for a bot name nobody checked has no login, no superuser and no bypass of row-level security, and does not carry the name.")
        impl.symbol("without_the_right_to_make_roles_only_the_user_reads", file = "crates/botd-store/tests/log.rs", purpose = "A database user that cannot make roles gives agents Unavailable and leaves the user's reads working.")
        impl.symbol("a_caller_reads_as_its_role_says", file = "crates/botd-server/src/activity.rs", purpose = "The operator reads everything, an agent with a thread reads that thread, and an agent with none and an observer read nothing.")
        impl.symbol("an_agent_has_the_thread_of_its_nearest_harness_process", file = "crates/botd-server/src/lib.rs", purpose = "A peer in a harness process's group, or below it, has that process's thread, and an entry with no thread gives none.")
        impl.symbol("the_activity_log_is_read_by_operators_and_agents_and_pruned_by_operators", file = "crates/botd-server/src/connection.rs", purpose = "The role table lets operators and agents ask, operators alone prune, and observers do neither.")
        impl.symbol("an_agent_reads_only_the_log_of_its_own_session", file = "crates/botd/tests/claude.rs", purpose = "Two agents run bot log in their harness processes against a real server. Each reads one thread, cannot reset its role, and cannot prune, and the user reads both.")
        impl.symbol("a_bot_reads_the_log_as_itself_only_when_it_oversees_bots", file = "crates/botd-engine/tests/access.rs", purpose = "The standing thread of a bot whose oversee names bots reads as the bot with exactly the bots it oversees, read from its file at the time of the request. A bot that oversees none, a worker, and a thread of no bot read their own thread.")
    ]
    unverified = [
        impl.Gap { reason = "The statement says a connection logged in as the bot's own role and a row limit. The code logs in as one login role that holds no table privilege, and runs each question as the reader's role by SET LOCAL ROLE, as the brief asked, so the statement should say so, and a filter has a limit of its own but a raw statement is held by the answer's size and its limit of 1000 rows. A bot reaches the bots in the list it was last made with and no others, and the statement's word 'reaches' should say it does not follow a chain. The store tests prove the bot's role and its list, but no caller passes a bot yet, because bots do not exist, so only sessions are proven end to end. The advisory lock functions, in all eight forms, are revoked from PUBLIC where the owner may, and where they are not an agent can still take a lock, but none blocks botd: its writers lock a table that no reader role holds a privilege on, and take no advisory lock. The one advisory lock botd takes, to make that table, is taken only while the table is missing, in a database no reader role has been made in. A step's written time is the database clock's, ordered by the write lock every writer holds, so a clock that steps back could hide rows from a follower for the length of the step. The login's password is kept in plain text in meta, which only the owner reads. A dump holds it too, and a restore removes the copy it loads. Not run on PostgreSQL 18, which CI uses." }
    ]
}

impl.Bind(ref.component("harness_api")) {
    owns = [impl.glob("crates/botd-harness/**")]
    code = [
        impl.symbol("HarnessDriver", purpose = "One configured profile: probes it, declares its capabilities and opens sessions.")
        impl.symbol("HarnessSession", purpose = "One live native session: binds threads, starts, interrupts and answers turns, and closes. Its docs hold the call contract: every call may be abandoned at a deadline or cut short by an interrupt or a close, so adapters must be cancel-safe, and a dropped session terminates its process group.")
        impl.symbol("Session", purpose = "A live session and its bounded event channel, which pushes back on the adapter's reader when the engine falls behind.")
        impl.symbol("HarnessEvent", purpose = "The normalized events a session emits, and the engine commands each maps to.")
        impl.symbol("ids::request", purpose = "Derives a request id from the thread, the turn and the harness's native id, so a native id a harness reuses in a later turn or process names a new request, and a turn id another thread also uses names another one.")
        impl.symbol("ProcessLedger", purpose = "Spawns every harness process as the leader of its own process group, and holds the ledger folder's owner lock so a second live server cannot share it.")
        impl.symbol("ProcessLedger::spawn", purpose = "Refuses a program that is not an absolute path to an executable file, then starts it behind a shell gate that waits on stdin, writes the ledger entry durably, then releases the gate, so the program runs only once its entry is on disk. The program gets exactly the environment it was given, and its stderr is kept as a bounded tail unless the caller asks otherwise.")
        impl.symbol("ProcessLedger::reap", purpose = "Kills another server's groups whose leader still has the recorded start time, or whose leader is gone while the group has members, and leaves a reused pid alone. A group it could not kill keeps its entry and is reported as survived. An unreadable entry is set aside, the newest sixteen kept, and reported; an entry a crash left under its temporary name is reaped like any other.")
        impl.symbol("StartTime", purpose = "A process start time that reads the same in every time zone and locale: the kernel's boot id and start ticks on Linux, a UTC timestamp from ps elsewhere.")
        impl.symbol("OwnedProcess::terminate", purpose = "Closes stdin, waits a grace period, then kills the whole group and removes the ledger entry.")
    ]
}

impl.Bind(ref.interface("harness_adapter")) {
    code = [impl.symbol("HarnessDriver"), impl.symbol("HarnessSession"), impl.symbol("HarnessEvent")]
}

impl.Bind(ref.component("harness_api").operation("drive_session")) {
    code = [impl.symbol("HarnessSession"), impl.symbol("ProcessLedger::spawn"), impl.symbol("ProcessLedger::reap")]
    verified_by = [
        impl.symbol("closing_a_process_kills_its_whole_group_and_removes_its_entry", file = "crates/botd-harness/tests/ledger.rs", purpose = "A leader and a backgrounded grandchild in its group both die when the process is closed, and the ledger entry is removed.")
        impl.symbol("a_program_runs_only_once_its_entry_is_durable", file = "crates/botd-harness/tests/ledger.rs", purpose = "The program finds its own ledger entry on disk when it first runs.")
        impl.symbol("a_killed_servers_groups_are_reaped_at_the_next_start", file = "crates/botd-harness/tests/ledger.rs", purpose = "A server process holding a ledger entry is SIGKILLed; the next ledger's reap kills the leader and its grandchild and removes the entry.")
        impl.symbol("a_restart_in_another_time_zone_still_reaps", file = "crates/botd-harness/tests/ledger.rs", purpose = "A server in one time zone records a process and a reaper in another kills it: the start time does not depend on the zone.")
        impl.symbol("a_group_whose_leader_died_is_still_reaped", file = "crates/botd-harness/tests/ledger.rs", purpose = "When the leader is gone but its group still has a member, reap kills the group.")
        impl.symbol("a_pid_reused_by_another_process_is_not_killed", file = "crates/botd-harness/tests/ledger.rs", purpose = "An entry whose pid now names a process with another start time is removed and the process is left running.")
        impl.symbol("an_unreadable_entry_is_set_aside_and_the_rest_are_reaped", file = "crates/botd-harness/tests/ledger.rs", purpose = "A corrupt entry is renamed aside and reported, and the readable entries beside it are still reaped.")
        impl.symbol("an_entry_a_crash_left_unrenamed_is_reaped", file = "crates/botd-harness/tests/ledger.rs", purpose = "A complete entry left under its temporary name is reaped, and a partial one is removed and reported.")
        impl.symbol("a_ledger_folder_has_one_live_owner", file = "crates/botd-harness/tests/ledger.rs", purpose = "A second ledger on the same folder is refused while the first is open, and allowed once it closes.")
        impl.symbol("the_program_gets_exactly_the_environment_it_was_given", file = "crates/botd-harness/tests/ledger.rs", purpose = "The gate's shell adds no variable of its own, and a caller's own PWD and SHLVL reach the program unchanged.")
        impl.symbol("a_program_the_gate_would_not_run_is_refused_with_a_reason", file = "crates/botd-harness/tests/ledger.rs", purpose = "A relative, dash-prefixed, missing, `=`-holding or non-executable program is refused with a reason and leaves no entry.")
        impl.symbol("stderr_is_kept_and_never_blocks_the_process", file = "crates/botd-harness/tests/ledger.rs", purpose = "A process writing a megabyte to stderr never waits on the pipe, and the last bytes it wrote are kept, bounded.")
        impl.symbol("unreadable_entries_set_aside_are_bounded", file = "crates/botd-harness/tests/ledger.rs", purpose = "Of twenty unreadable entries set aside, the newest sixteen stay.")
        impl.symbol("a_crash_while_a_turn_is_running_recovers", file = "crates/botd-engine/tests/crash.rs", purpose = "An engine process is SIGKILLed while its fake harness ignores stdin EOF and has a grandchild; the next engine start kills both before it returns, with every turn recovered after the reap. The other crash tests show fakes exit when the dead server's pipe closes. Real harnesses exiting on stdin EOF is each adapter's part and is not covered here.")
        impl.symbol("an_interrupt_the_harness_ignores_closes_the_session", file = "crates/botd-engine/tests/session.rs", purpose = "An interrupt the fake acknowledges and ignores times out; the engine closes the session, which kills its group, removes its entry and ends the turn interrupted.")
        impl.symbol("a_harness_that_never_answers_is_abandoned_at_the_deadline", file = "crates/botd-engine/tests/session.rs", purpose = "A harness that reads nothing fails the turn at the call deadline, and its process is killed.")
        impl.symbol("an_interrupt_cuts_through_a_call_that_never_returns", file = "crates/botd-engine/tests/session.rs", purpose = "An interrupt during a call that would never return ends the turn interrupted within seconds and kills the process.")
        impl.symbol("shutdown_cuts_through_a_call_that_never_returns_and_a_stuck_checkpoint", file = "crates/botd-engine/tests/session.rs", purpose = "Shutdown returns within seconds with a harness call or a checkpoint capture stuck, and leaves no ledger entry.")
        impl.symbol("a_harness_that_dies_mid_turn_fails_the_turn", file = "crates/botd-engine/tests/session.rs", purpose = "A harness process that exits mid-turn fails the turn, closes what it opened, leaves no entry, and the next turn gets a new process.")
        impl.symbol("an_idle_session_is_closed_and_the_next_turn_resumes", file = "crates/botd-engine/tests/session.rs", purpose = "A session idle past its deadline is closed and its process gone; the next turn opens a new one that resumes the native thread.")
        impl.symbol("exported_functions_do_not_open_the_gate", file = "crates/botd-harness/src/process.rs", purpose = "With a function named read, exit, exec or unset exported in its environment, the gate's shell still waits for the release and runs nothing without it.")
        impl.symbol("shutdown_returns_while_a_binding_waits_unread", file = "crates/botd-engine/tests/lifecycle.rs", purpose = "Shutdown returns while the harness's binding of the thread waits unread in the actor's mailbox, and no process or ledger entry is left.")
        impl.symbol("an_interrupt_before_a_queued_start_keeps_the_turn_from_the_harness", file = "crates/botd-engine/tests/session.rs", purpose = "An interrupt that reaches a turn's start while it waits behind an idle session's close ends the turn interrupted without the harness getting it, and the thread runs the next turn.")
        impl.symbol("a_turn_that_leaves_its_thread_broken_closes_the_session", file = "crates/botd-engine/tests/session.rs", purpose = "A turn the harness ends with its native thread broken closes the session though the process would run on, and the next turn gets a new process.")
        impl.symbol("a_turn_on_another_instance_gets_a_session_of_its_own", file = "crates/botd-engine/src/actor/tests.rs", purpose = "A turn for another profile does not run on the session the last turn left open; that profile opens its own.")
    ]
}

impl.Bind(ref.component("harness_claude")) {
    owns = [impl.glob("crates/botd-harness-claude/**")]
}

impl.Bind(ref.component("harness_codex")) {
    owns = [impl.glob("crates/botd-harness-codex/**")]
}

impl.Bind(ref.component("harness_acp")) {
    owns = [impl.glob("crates/botd-harness-acp/**")]
}

impl.Bind(ref.component("harness_pi")) {
    owns = [impl.glob("crates/botd-harness-pi/**")]
}

impl.Bind(ref.component("harness_bitloop")) {
    owns = [impl.glob("crates/botd-harness-bitloop/**")]
}

impl.Bind(ref.component("bitloop")) {
    owns = [impl.glob("crates/bitloop/**")]
}

impl.Bind(ref.component("bitloop_tools")) {
    owns = [impl.glob("crates/bitloop-tools/**")]
}

impl.Bind(ref.component("vcs")) {
    owns = [impl.glob("crates/botd-vcs/**")]
}

impl.Bind(ref.component("engine")) {
    owns = [impl.glob("crates/botd-engine/**")]
    code = [
        impl.symbol("Engine::start", purpose = "Reaps the dead server's process groups, opens the store, starts an actor for every thread with a turn in flight, a pending effect or a queued turn, and returns once each has recovered or stopped. A thread the store refused twice is logged and named in the boot result, and the rest still boot.")
        impl.symbol("Engine::dispatch", purpose = "Routes a client command to its thread's actor and returns the committed outcome. ReservedCommandId for a version 5 command id, the kind the engine derives, before anything is decided; Unavailable once the engine is stopping or while the thread's actor waits to restart; CommandIdTaken when the client reused an id from another stream, with the thread running on; ThreadStopped for a thread the store refused twice.")
        impl.symbol("Engine::subscribe", purpose = "Committed events, once durable, on a channel of their own.")
        impl.symbol("Engine::subscribe_deltas", purpose = "Streaming deltas on a separate bounded channel, so a flood of them never pushes committed events out of a subscriber's buffer.")
        impl.symbol("Engine::shutdown", purpose = "Stops taking commands and closes every session, cutting short any harness call or checkpoint capture in flight.")
        impl.symbol("Checkpointer", purpose = "The seam where vcs captures turn-end checkpoints. NoCheckpoints settles with none until vcs is wired in.")
    ]
}

impl.Bind(ref.component("engine").operation("read_activity")) {
    code = [impl.symbol("Engine::read_activity", purpose = "Reads the log for a viewer the server names, on a blocking thread, through the reader of the user or the reader of the agents, each behind a lock of its own, and puts back the bodies kept in attachment files. An agent waits its turn in a line of eight without holding a thread, and one that finds the line full is refused.")]
    verified_by = [
        impl.symbol("the_operator_reads_and_prunes_the_activity_log", file = "crates/botd-server/tests/wire.rs", purpose = "Over the socket, the operator gets the events its commands made, a statement's rows, the codes of a write and a bad id, and a prune date that is none refused as malformed.")
        impl.symbol("an_agent_reads_only_the_log_of_its_own_session", file = "crates/botd/tests/claude.rs", purpose = "An agent in a harness process reads its own thread through bot log.")
        impl.symbol("an_agents_slow_questions_do_not_hold_up_the_user", file = "crates/botd-engine/tests/activity.rs", purpose = "Three agent questions that sleep for three seconds do not delay the user's, which answers at once.")
        impl.symbol("many_slow_agent_questions_leave_a_blocking_thread_for_the_user", file = "crates/botd-engine/tests/activity.rs", purpose = "On a runtime with four blocking threads, twenty slow agent questions fill a line of eight and the other twelve are refused at once, and the user's question is answered without waiting for them.")
    ]
}

impl.Bind(ref.component("engine").operation("prune_activity")) {
    code = [impl.symbol("Engine::prune_activity", purpose = "Deletes the steps before an instant through the store's prune function, which queues the body files they linked, deletes the queued files no step or event names, the ones an earlier prune left included, and records a log.pruned step with the counts and the files left.")]
    verified_by = [
        impl.symbol("prune_deletes_old_steps_and_never_events", file = "crates/botd-store/tests/log.rs", purpose = "A prune deletes steps before the cutoff, leaves every event, and leaves the trigger refusing every other delete.")
        impl.symbol("an_agent_cannot_prune", file = "crates/botd-store/tests/log.rs", purpose = "A reader role has no right to run the prune function.")
        impl.symbol("prune_deletes_the_body_files_nothing_names_any_more", file = "crates/botd-store/tests/log.rs", purpose = "A body file is deleted when no remaining step links it and no event names it, and kept while a step or an event does.")
        impl.symbol("a_body_file_a_prune_could_not_remove_goes_with_the_next_prune", file = "crates/botd-store/tests/log.rs", purpose = "A body file that cannot be removed stays queued and is counted as left, and the next prune, which deletes no step, removes it.")
        impl.symbol("reading_and_pruning_the_log_leave_a_write_in_flight_alone", file = "crates/botd-engine/tests/activity.rs", purpose = "A row read in full and a prune leave a temporary file of a write in flight where it is, because the folder is opened once.")
        impl.symbol("prune_deletes_steps_and_never_events", file = "crates/botd/tests/log.rs", purpose = "bot log prune against a real server deletes steps, leaves the event count, and records log.pruned.")
    ]
}

impl.Bind(ref.component("engine").operation("dispatch")) {
    code = [impl.symbol("Engine::dispatch")]
    verified_by = [
        impl.symbol("a_turn_runs_from_message_to_settled", file = "crates/botd-engine/tests/turn.rs", purpose = "A sent message runs through the real store and the fake harness as a real process to a settled turn, with the exact stored event sequence, its items, usage and the native thread recorded.")
        impl.symbol("a_message_sent_again_with_its_id_changes_nothing", file = "crates/botd-engine/tests/turn.rs", purpose = "Dispatching a message again with its command id returns the first outcome and stores nothing.")
        impl.symbol("a_command_the_profile_does_not_allow_is_rejected", file = "crates/botd-engine/tests/lifecycle.rs", purpose = "A thread on a profile that is not configured, and a permission mode the profile does not declare are rejected with a stored rejection that a retry under the same id gets back.")
        impl.symbol("an_interrupt_of_a_harness_that_has_none_closes_the_session", file = "crates/botd-engine/tests/session.rs", purpose = "An interrupt on a profile that declares no interrupt is accepted and never sent; the engine closes the session, the turn ends interrupted, the process is gone and the next turn gets a new one.")
        impl.symbol("an_interrupt_does_not_drop_an_end_the_harness_already_reported", file = "crates/botd-engine/src/actor/tests.rs", purpose = "On a profile with no interrupt, a turn end the harness reported before the interrupt arrived is passed on with its outcome, and the close that follows ends no turn.")
        impl.symbol("commands_after_shutdown_are_unavailable", file = "crates/botd-engine/tests/lifecycle.rs", purpose = "After shutdown, commands for a known and an unknown thread are Unavailable, nothing is stored and no harness starts.")
        impl.symbol("an_interrupt_stops_the_turn_and_the_session_takes_the_next", file = "crates/botd-engine/tests/session.rs", purpose = "An interrupt of a running turn reaches the harness once and ends the turn interrupted; the same process takes the next turn.")
        impl.symbol("a_command_id_used_on_another_thread_is_refused_and_the_turn_runs_on", file = "crates/botd-engine/tests/lifecycle.rs", purpose = "A command id already used on another thread is answered CommandIdTaken naming that stream; the running turn and its process go on, and the thread takes further commands.")
        impl.symbol("a_turn_id_used_on_two_threads_runs_on_both_and_after_a_restart", file = "crates/botd-engine/tests/lifecycle.rs", purpose = "One turn id on two threads runs to completion on both, and with both in flight a restart recovers both with nothing unrecovered.")
        impl.symbol("a_refusal_under_a_derived_id_is_not_kept_and_a_clients_is", file = "crates/botd-engine/src/actor/tests.rs", purpose = "A rejection under a client id is kept for a retry; one under an id the engine derives is not, so the step can commit later under the same id.")
        impl.symbol("an_answer_is_handed_out_only_while_its_turn_runs", file = "crates/botd-engine/src/actor/tests.rs", purpose = "An answer owed to the harness is handed to the runner while its turn runs and not once the turn has settled.")
        impl.symbol("a_command_under_an_id_the_engine_derives_is_refused_and_the_turn_runs_on", file = "crates/botd-engine/tests/lifecycle.rs", purpose = "An interrupt sent under the id the engine derives for its effect is refused; on two turns in a row the thread takes the next command, the turn and its process run on, and a real interrupt still ends it.")
        impl.symbol("a_client_id_where_the_engine_derives_its_ids_is_the_clients_error", file = "crates/botd-engine/src/actor/tests.rs", purpose = "Derived ids are version 5 and fresh ones are not; dispatch refuses a version 5 id as ReservedCommandId, and a client batch the store refuses for owing an effect under its own id is the client's error, writes nothing and leaves the actor running.")
        impl.symbol("a_thread_waiting_to_restart_answers_unavailable", file = "crates/botd-engine/src/actor/tests.rs", purpose = "While a thread's actor waits to restart, a command is Unavailable and starts no actor; once the pause is over the same command goes through.")
    ]
}

impl.Bind(ref.component("engine").operation("ingest_harness_event")) {
    code = [
        impl.symbol("Actor::keep_secrets_out", purpose = "Replaces every secret in the events a harness or the engine decided, in the one place they become events.")
        impl.symbol("Redactor::redact_json", file = "crates/botd-store/src/redact.rs", purpose = "Redacts an event by way of the JSON it serializes to, and says whether a secret was in it.")
    ]
    verified_by = [
        impl.symbol("a_secret_a_harness_prints_never_reaches_the_event_log", file = "crates/botd-engine/tests/activity.rs", purpose = "A secret a harness prints in a reply, a command and its output is replaced in every event before it is stored.")
        impl.symbol("a_turn_runs_from_message_to_settled", file = "crates/botd-engine/tests/turn.rs", purpose = "Harness items, a command, usage and the turn end are committed as events in order.")
        impl.symbol("streamed_text_reaches_subscribers_as_deltas", file = "crates/botd-engine/tests/session.rs", purpose = "Streamed text reaches a delta subscriber in order, for its thread and turn, and adds up to the message the item settles with.")
        impl.symbol("a_subscriber_sees_every_committed_event_once_in_order", file = "crates/botd-engine/tests/session.rs", purpose = "A subscriber sees each stored event once, in sequence order, and exactly the events the store holds.")
        impl.symbol("a_prompt_the_harness_dropped_is_recorded_as_not_delivered", file = "crates/botd-engine/tests/session.rs", purpose = "A turn whose prompt the harness dropped ends interrupted with the drop stored and the prompt not delivered.")
        impl.symbol("a_new_session_reusing_a_native_request_id_asks_again", file = "crates/botd-engine/tests/approval.rs", purpose = "A second process asking under the native request id the first one used opens a new request that the user answers.")
        impl.symbol("an_event_for_another_thread_is_dropped", file = "crates/botd-engine/tests/session.rs", purpose = "An item the session reports for another thread is not stored on this one.")
        impl.symbol("a_session_that_ends_after_its_turn_does_not_end_the_next", file = "crates/botd-engine/tests/session.rs", purpose = "A harness that dies at the end of each of three queued turns fails each turn for its own process's exit: a session's late end never ends the turn after it.")
        impl.symbol("a_session_that_ends_without_reporting_its_turn_ends_it", file = "crates/botd-engine/tests/session.rs", purpose = "A session whose process exits without reporting the turn ended fails that turn.")
        impl.symbol("a_session_end_ends_only_the_turn_it_names", file = "crates/botd-engine/src/actor/tests.rs", purpose = "A session end that names no turn leaves a starting turn alone; one that names it fails it.")
    ]
}

impl.Bind(ref.component("engine").operation("settle_turn")) {
    verified_by = [
        impl.symbol("a_turn_runs_from_message_to_settled", file = "crates/botd-engine/tests/turn.rs", purpose = "The settle effect commits the turn settled with its checkpoint, and nothing stays pending.")
        impl.symbol("queued_messages_run_one_turn_after_another", file = "crates/botd-engine/tests/turn.rs", purpose = "A queued message starts once the turn before it settles.")
        impl.symbol("a_turn_whose_start_failed_settles_once_its_harness_is_gone", file = "crates/botd-engine/tests/session.rs", purpose = "A turn whose start missed its deadline has its turn-end checkpoint captured with no harness process alive, and fails for the deadline.")
        impl.symbol("a_turn_whose_answer_was_refused_settles_once_its_harness_is_gone", file = "crates/botd-engine/tests/session.rs", purpose = "A turn whose answer the harness refused has its turn-end checkpoint captured with no harness process alive, and fails for the refusal, not the harness's exit.")
    ]
}

impl.Bind(ref.component("engine").operation("recover")) {
    code = [impl.symbol("Engine::start")]
    verified_by = [
        impl.file("crates/botd-engine/tests/crash.rs", purpose = "An engine process is SIGKILLed with a turn queued, starting, running, waiting on the user, waiting on an answer the harness has not taken, and finishing; the next start settles it before returning (interrupted, or with the harness's outcome when finishing), closes every item and request, leaves no effect pending, starts the queued turn, and answers nothing the user did not. Worker reports and bot inboxes are not built yet and are not covered.")
        impl.symbol("a_thread_whose_actor_stopped_recovers_as_at_boot", file = "crates/botd-engine/tests/lifecycle.rs", purpose = "A thread whose actor stopped on a failing store closes its session, and its next actor settles the turn interrupted and takes new turns.")
        impl.symbol("a_thread_the_store_refuses_every_time_stops_and_the_rest_boot", file = "crates/botd-engine/src/actor/tests.rs", purpose = "A thread whose recovery the store refuses every time is named in the boot result, answers ThreadStopped without a restart loop and writes nothing, while another thread takes commands.")
        impl.symbol("a_store_failure_while_a_binding_waits_unread_restarts_the_thread", file = "crates/botd-engine/tests/lifecycle.rs", purpose = "An actor that stops on a store failure while the harness's binding of the thread waits unread in its mailbox closes the session and steps aside; the thread answers again, its starting turn settles interrupted and no process is left.")
    ]
}

impl.Bind(ref.invariant("bot_has_one_standing_thread")) {
    verified_by = [
        impl.symbol("a_bot_gets_one_standing_thread_that_a_second_set_and_a_restart_keep", file = "crates/botd-engine/tests/bots.rs", purpose = "Setting the same bots again and starting the engine again adds no event and keeps the thread; the thread carries the bot's role, name and home.")
        impl.symbol("renaming_a_bot_keeps_its_thread_and_a_new_harness_replaces_it", file = "crates/botd-engine/tests/bots.rs", purpose = "A rename under the same id keeps the thread, a new profile archives it and opens another, a file that failed to load keeps its bot, and a file that is gone removes the bot and keeps its thread.")
        impl.symbol("a_replaced_standing_thread_reads_what_is_open_and_a_failing_delivery_backs_off", file = "crates/botd-engine/tests/tasks.rs", purpose = "A standing thread that replaces another is told, in its inbox, which tasks are open, and an inbox item whose delivery keeps failing is tried again with a growing wait, never in a loop.")
        impl.symbol("a_task_is_read_by_the_standing_thread_and_marked_working", file = "crates/botd-engine/tests/tasks.rs", purpose = "A task filed with a bot is given to its standing thread as a turn of its own, and is working once that turn has started.")
        impl.symbol("the_first_start_writes_chief_and_a_restart_keeps_its_standing_thread", file = "crates/botd-server/tests/wire.rs", purpose = "Through the server and the wire, the shell lists chief with its standing thread, and a restart lists the same bot and thread and no second one.")
        impl.file("crates/botd-domain/tests/bots.rs", purpose = "The bot reducer: a declaration registers, renames, describes or revives a bot and opens a standing thread that replaces the last, the same declaration decides nothing, and a removed bot comes back with its thread.")
    ]
}

impl.Bind(ref.component("engine").state("decision")) {
    code = [
        impl.symbol("Decision", file = "crates/botd-domain/src/thread/decision.rs", purpose = "One decision on its thread's stream: its kind (a question an agent raised, or an attention item botd raised with its cause), the task it names, its question and options, the time it was raised, and whether it is open, answered or withdrawn.")
        impl.symbol("Raise", file = "crates/botd-domain/src/thread/decision.rs", purpose = "What is raised, and only what its kind takes: a question, which may name a task and offer options, or an attention item with its cause.")
        impl.symbol("answer", file = "crates/botd-domain/src/thread/decision.rs", purpose = "Answers an open question with one of its options or words of the person's own, and queues the answer for the thread in the same batch. The same answer again holds, and a different one is refused with how the decision ended. An attention item has no answer.")
        impl.symbol("withdraw", file = "crates/botd-domain/src/thread/decision.rs", purpose = "Takes back a decision, once, for the thread that raised it. An answered decision and an attention item cannot be taken back this way.")
        impl.symbol("withdraw_where", file = "crates/botd-domain/src/thread/decision.rs", purpose = "Takes back every open decision a scope names: the questions of a task that ended, or the attention items of a cause that is gone.")
        impl.symbol("agent_decisions", file = "crates/botd-server/src/summary.rs", purpose = "The shell's queue entry for each open decision of a thread, with the task it counts for and the time it was raised, so the queue holds each one once and drops it when it ends.")
    ]
    verified_by = [
        impl.file("crates/botd-domain/tests/decisions.rs", purpose = "The decisions of a thread: raised once and held on a retry, answered with an option or words, answered once, bounded in question, options and number, withdrawn when their task ends or their thread stops, and attention items listed once per cause.")
        impl.file("crates/botd-domain/tests/queue_rules.rs", purpose = "A text that must say something is refused as empty before it is refused as long, a turn says where its message came from, a command to raise a decision carries what its kind takes, and a journal line is a status unless it says it is a note.")
        impl.symbol("a_finished_task_counts_none_of_its_workers_questions_while_they_are_still_queued", file = "crates/botd-server/src/summary/tests.rs", purpose = "A task that ended counts no decision of its worker, though the question stays in the queue until the effect that takes it back runs.")
        impl.symbol("a_decision_an_agent_raised_is_queued_counted_and_leaves_when_answered", file = "crates/botd-server/src/summary/tests.rs", purpose = "A decision enters the shell's queue when it is raised, counts on its thread and its task, and leaves when it is answered.")
        impl.symbol("an_attention_item_is_queued_with_its_cause_and_belongs_to_no_task", file = "crates/botd-server/src/summary/tests.rs", purpose = "An attention item is queued with its cause, counts on its thread and no task, and leaves when its cause is gone.")
        impl.symbol("a_workers_question_counts_for_its_task_and_goes_when_it_is_withdrawn", file = "crates/botd-server/src/summary/tests.rs", purpose = "A worker's question counts for its task and leaves the queue when it is withdrawn.")
        impl.file("crates/botd-protocol/tests/decisions.rs", purpose = "The shell's queue folds an opened decision at the end once and a closed one away, reads as the frames page writes it, and a snapshot from a server before it reads with none.")
    ]
}

impl.Bind(ref.component("engine").operation("raise_decision")) {
    code = [
        impl.symbol("Engine::raise_decision", file = "crates/botd-engine/src/tools/decisions.rs", purpose = "Records a question on the calling thread's stream under an id derived from the call, so a retry answers the first, and returns at once. A worker names only its own task, and the bot any open task of its own.")
        impl.symbol("Engine::withdraw_decision", file = "crates/botd-engine/src/tools/decisions.rs", purpose = "Takes back a question of the calling thread, once. It refuses an answered decision, an attention item and a thread's other threads' decisions.")
        impl.symbol("Actor::memory_missing", file = "crates/botd-engine/src/actor/memory.rs", purpose = "Raises the attention item that a priming or a recording found the memory server unreachable or refusing the bot's credentials, once while one is open and with no command written for a turn that finds it open. A server that is only slow raises nothing.")
        impl.symbol("Actor::memory_reached", file = "crates/botd-engine/src/actor/memory.rs", purpose = "Takes the memory attention item out of the queue when the memory server next answers for the thread, whether it took the memory or refused it for good.")
        impl.symbol("Actor::refused_beforehand", file = "crates/botd-engine/src/actor/decisions.rs", purpose = "Refuses a question that names a task which is no longer open, on the bot's stream when the command is committed, so a task that ended after the tool read it takes no question.")
        impl.symbol("Actor::archiving", file = "crates/botd-engine/src/actor/decisions.rs", purpose = "Before a replaced standing thread is archived, asks its open questions again on its successor under ids derived from the old ones, and waits while the successor is not there.")
    ]
    verified_by = [
        impl.symbol("a_decision_is_durable_when_the_call_returns_and_its_answer_reaches_the_thread", file = "crates/botd-engine/tests/decisions.rs", purpose = "A decision is in the thread's stream when the call returns, with the agent not held up, and the answer is read by the thread in a turn of its own.")
        impl.symbol("raising_the_same_decision_in_a_turn_again_answers_the_first", file = "crates/botd-engine/tests/decisions.rs", purpose = "The same call in the same turn raises one decision.")
        impl.symbol("a_decision_names_only_a_task_the_caller_may", file = "crates/botd-engine/tests/decisions.rs", purpose = "A worker names only its own task, and the bot any open task of its own and none of another bot's.")
        impl.symbol("a_decision_has_a_bounded_question_options_and_count", file = "crates/botd-engine/tests/decisions.rs", purpose = "A question, an option and the number of open questions are bounded, and the refusal names the limit.")
        impl.symbol("a_decision_is_taken_back_once_and_only_by_the_thread_that_raised_it", file = "crates/botd-engine/tests/decisions.rs", purpose = "A decision is withdrawn once and only by the thread that raised it.")
        impl.symbol("a_decision_is_a_step_of_the_activity_log", file = "crates/botd-engine/tests/decisions.rs", purpose = "A decision raised and answered are steps of the activity log.")
        impl.symbol("a_turn_that_ran_without_its_memory_puts_an_item_in_the_queue", file = "crates/botd-engine/tests/bots.rs", purpose = "A turn that ran without its memory puts an attention item in the queue.")
        impl.symbol("a_slow_memory_server_does_not_put_an_item_in_the_queue", file = "crates/botd-engine/tests/bots.rs", purpose = "A memory server that answers too late for the priming deadline puts no item in the queue.")
        impl.symbol("a_memory_server_that_refuses_the_bots_token_says_so_in_the_item", file = "crates/botd-engine/tests/bots.rs", purpose = "A memory server that does not know the bot's token puts an item in the queue that says the credentials were refused.")
        impl.symbol("the_memory_item_is_one_fact_and_goes_when_the_server_answers", file = "crates/botd-engine/src/actor/tests.rs", purpose = "The memory item is one fact however many turns find the server down, and a recording that is stored or dropped takes it away.")
        impl.symbol("a_replaced_standing_thread_asks_its_open_questions_again_on_the_new_one", file = "crates/botd-engine/tests/decisions.rs", purpose = "The open questions of a replaced standing thread are open on the new one before the old is archived, and an answer reaches the new thread.")
        impl.symbol("two_questions_whose_options_run_together_are_two_questions", file = "crates/botd-engine/tests/decisions.rs", purpose = "Two calls whose options run together when joined are two questions, because each part of a call's identity is length-prefixed.")
        impl.symbol("a_decision_an_agent_raised_is_answered_over_the_wire", file = "crates/botd-server/tests/captures.rs", purpose = "Through the endpoint, a question reaches the shell's queue and its task's count.")
    ]
}

impl.Bind(ref.component("engine").operation("answer_decision")) {
    code = [
        impl.symbol("answer", file = "crates/botd-domain/src/thread/decision.rs", purpose = "Answers an open question on the thread's stream, as the thread's own command so a retry under the same id gets the first outcome, and queues the answer for the thread in the same batch.")
        impl.symbol("allowed", file = "crates/botd-server/src/connection.rs", purpose = "Lets an operator send a thread command, the answer to a decision among them, and refuses an observer, an agent and an unknown peer.")
    ]
    verified_by = [
        impl.symbol("a_decision_is_durable_when_the_call_returns_and_its_answer_reaches_the_thread", file = "crates/botd-engine/tests/decisions.rs", purpose = "An answer is recorded with the inbox item that carries it, and the thread reads it.")
        impl.symbol("a_decision_survives_a_restart_and_its_answer_still_reaches_the_thread", file = "crates/botd-engine/tests/decisions.rs", purpose = "A decision stays open across a restart, and an answer given after it reaches the thread.")
        impl.symbol("a_worker_asks_about_its_own_task_and_its_answer_reaches_the_worker", file = "crates/botd-engine/tests/decisions.rs", purpose = "A worker's question is answered on the worker's thread and read by the worker.")
        impl.symbol("the_person_answers_only_what_is_open_and_a_choice_is_one_of_the_options", file = "crates/botd-engine/tests/decisions.rs", purpose = "An answer to a decision that is answered, withdrawn or unknown is refused with how it ended, and a choice must be one of the options.")
        impl.symbol("a_decision_an_agent_raised_is_answered_over_the_wire", file = "crates/botd-server/tests/captures.rs", purpose = "Through the wire, an answer closes the decision in the queue, the same answer again holds, and a different one is refused.")
        impl.symbol("thoughts_and_answers_are_sent_by_operators_alone", file = "crates/botd-server/src/connection.rs", purpose = "An operator answers a decision with a thread command, and an observer, an agent and an unknown peer cannot.")
    ]
    unverified = [impl.Gap { reason = "A second answer to a decision is refused only when it differs from the first. The same answer again holds and changes nothing, as for a harness request, so that a client that lost the outcome can send it again under a new command id. The answer is the `answer_decision` thread command, sent with `thread_command` as an answer to a harness request is sent with `answer_request`, and the queue is the two lists, `decisions` and `agent_decisions`. There is no request of its own for it." }]
}

impl.Bind(ref.component("engine").operation("capture")) {
    code = [
        impl.symbol("Engine::capture", file = "crates/botd-engine/src/captures.rs", purpose = "Stores a thought on the bot's stream under a capture id derived from the command id, with the effect that puts it in the standing thread's inbox, and answers once it is committed.")
        impl.symbol("capture", file = "crates/botd-server/src/captures.rs", purpose = "Takes the capture request, names the default bot when none is named, and maps what the engine refused to the wire's codes.")
        impl.symbol("queue_capture", file = "crates/botd-engine/src/captures.rs", purpose = "Puts a capture in a standing thread's inbox once: not again when the thread already holds it, and not when the bot has filed it.")
    ]
    verified_by = [
        impl.symbol("a_thought_is_stored_then_read_by_the_standing_thread_with_what_to_do_with_it", file = "crates/botd-engine/tests/captures.rs", purpose = "A thought is read by the standing thread with how to file it and the open tasks it may go to.")
        impl.symbol("handing_over_the_same_thought_again_stores_it_once", file = "crates/botd-engine/tests/captures.rs", purpose = "The same command stores one thought and answers the same capture.")
        impl.symbol("a_thought_for_no_bot_or_with_no_words_is_refused", file = "crates/botd-engine/tests/captures.rs", purpose = "An unknown bot, no words, too many words, an unknown project and a reserved command id are refused, and nothing is stored.")
        impl.symbol("a_thought_handed_over_as_the_server_stops_is_read_once_after_it_restarts", file = "crates/botd-engine/tests/captures.rs", purpose = "A thought stored as the server stops is in the standing thread's inbox after a restart and is read once.")
        impl.symbol("a_replaced_standing_thread_is_handed_the_thoughts_not_yet_filed", file = "crates/botd-engine/tests/captures.rs", purpose = "A new standing thread is handed the thoughts the old one did not file, and only those.")
        impl.symbol("a_thread_made_after_the_capture_does_not_queue_it_a_second_time", file = "crates/botd-engine/src/captures.rs", purpose = "A thread that already holds a capture in its inbox is not handed it again.")
        impl.symbol("a_capture_a_thread_does_not_hold_is_queued_until_the_bot_files_it", file = "crates/botd-engine/src/captures.rs", purpose = "A capture a thread does not hold is queued for it, until the bot files it.")
        impl.symbol("the_list_of_open_tasks_is_counted_in_characters_and_says_what_it_left_out", file = "crates/botd-engine/src/captures.rs", purpose = "The open tasks a thought lists are counted in characters, and what did not fit is said.")
        impl.symbol("a_thought_is_stored_over_the_wire_and_filed_by_the_bot", file = "crates/botd-server/tests/captures.rs", purpose = "Through the wire, a thought handed to the default bot is stored once however often it is sent.")
        impl.symbol("a_thought_that_cannot_be_stored_fails_with_the_code_the_page_names", file = "crates/botd-server/tests/captures.rs", purpose = "An unknown bot, an empty or long thought, an unknown project, a reserved id and no default bot fail with the codes the page names.")
        impl.file("crates/botd-domain/tests/captures.rs", purpose = "The bot stream's captures: stored once with their words and project, bounded, listed unfiled oldest first, and dropped from the list when filed.")
    ]
    unverified = [impl.Gap { reason = "The capture and its inbox item are not in one commit: the commit that stores the capture also holds the pending effect that puts the item in the standing thread's inbox, as for a task, so a crash between the two loses neither. A reply to a bot that has no standing thread yet is `unavailable`, which can be sent again." }]
}

impl.Bind(ref.component("engine").operation("file_capture")) {
    code = [
        impl.symbol("Engine::file_capture", file = "crates/botd-engine/src/tools/decisions.rs", purpose = "Files a capture as a note on an open task, as a subtask or as a task, in one commit with the task it makes, under ids derived from the capture. Filing the same way again answers where it went, and another way is refused with where it went. Only the bot's own thread may call it.")
        impl.symbol("Bot::file_capture", file = "crates/botd-domain/src/bot/captures.rs", purpose = "Decides where a capture went on the bot's stream: a note in the journal of an open task, a subtask that starts working, or a task that runs in the capture's project.")
        impl.symbol("Actor::checking", file = "crates/botd-engine/src/actor/decisions.rs", purpose = "After the standing thread settles a turn that read a thought, raises the attention item for each thought the bot left unfiled.")
    ]
    verified_by = [
        impl.symbol("a_thought_is_filed_as_a_note_a_subtask_or_a_task", file = "crates/botd-engine/tests/captures.rs", purpose = "A thought filed as a note, a subtask or a task makes what it says in one commit and leaves the unfiled thoughts.")
        impl.symbol("a_task_made_from_a_thought_runs_in_the_project_it_named", file = "crates/botd-engine/tests/captures.rs", purpose = "A task made from a thought runs in the project the thought named.")
        impl.symbol("filing_again_the_same_way_answers_the_same_task_and_another_way_is_refused", file = "crates/botd-engine/tests/captures.rs", purpose = "Filing again the same way answers the same task, and filing another way is refused with where it went.")
        impl.symbol("filing_names_a_capture_and_a_task_that_are_the_bots", file = "crates/botd-engine/tests/captures.rs", purpose = "A capture or a task that is not the bot's, or a task that is not open, is refused.")
        impl.symbol("a_worker_cannot_file_a_thought", file = "crates/botd-engine/tests/captures.rs", purpose = "A worker's token does not list the tool, and calling it is refused.")
        impl.symbol("a_thought_filed_before_the_bot_reads_it_is_never_read", file = "crates/botd-engine/tests/captures.rs", purpose = "A thought filed before the bot reads it is dropped from the inbox.")
        impl.symbol("a_thought_is_stored_over_the_wire_and_filed_by_the_bot", file = "crates/botd-server/tests/captures.rs", purpose = "Through the endpoint, the bot files a thought as a task and the shell lists it.")
    ]
}

impl.Bind(ref.component("cli").operation("capture")) {
    code = [impl.symbol("capture", file = "crates/botd/src/capture.rs", purpose = "bot capture: reads the thought from the words or standard input, names the bot and the project, hands the thought over under a command id that is the person's own or minted once and reused when the connection drops, prints the capture's id and says which bot took it.")]
    verified_by = [
        impl.symbol("a_thought_is_handed_over_from_the_command_line_and_the_bot_files_it", file = "crates/botd/tests/decisions.rs", purpose = "bot capture prints the capture's id and says which bot took it, takes the thought from standard input for `-`, and the bot files it.")
        impl.symbol("a_thought_that_cannot_be_handed_over_says_why", file = "crates/botd/tests/decisions.rs", purpose = "No thought, an unknown bot and an unknown project each fail with the reason and print no id.")
        impl.symbol("a_command_id_makes_a_second_try_of_a_thought_or_an_answer_do_nothing_more", file = "crates/botd/tests/decisions.rs", purpose = "A thought sent again under the id it was first sent under is stored once, a thought with no id is another thought, and an id that is not one is refused.")
        impl.symbol("a_command_with_no_answer_is_sent_again_under_its_id_and_then_reported", file = "crates/botd/src/session.rs", purpose = "A command whose connection drops is sent again under the same id, and when it still has no answer the id is reported for the person to try again with.")
    ]
    unverified = [impl.Gap { reason = "A host other than the local one is not reached." }]
}

impl.Bind(ref.component("cli").operation("decide")) {
    code = [
        impl.symbol("decide", file = "crates/botd/src/decisions.rs", purpose = "bot decide: lists the decision queue as one list, oldest first, each item with its id, where it came from and what it asks, and answers one by the start of its id, under a command id that is the person's own or minted once and reused when the connection drops. An agent's decision takes an option or words, an attention item has no answer, and it refuses inside a harness session.")
    ]
    verified_by = [
        impl.symbol("a_decision_is_told_listed_and_answered_from_the_command_line", file = "crates/botd/tests/decisions.rs", purpose = "A decision is listed with its question, options and task, answered by the start of its id with an option in any case, and leaves the list.")
        impl.symbol("an_item_that_needs_attention_is_listed_and_has_no_answer", file = "crates/botd/tests/decisions.rs", purpose = "An attention item is listed as needing attention, and answering it is refused.")
        impl.symbol("a_line_of_the_queue_holds_no_control_character", file = "crates/botd/src/decisions.rs", purpose = "What an agent wrote in a question, an option, a title or a summary prints with control characters as spaces.")
        impl.symbol("an_answer_is_an_option_whatever_its_case_and_words_otherwise", file = "crates/botd/src/decisions.rs", purpose = "Words that are an option, in any case, answer with the option, and other words are the person's own.")
        impl.symbol("the_queue_is_one_list_oldest_first", file = "crates/botd/src/decisions.rs", purpose = "A harness's requests and the decisions of agents are one list, ordered by the time each was raised.")
        impl.symbol("a_task_lists_what_the_server_says_waits_for_it_and_nothing_once_it_ended", file = "crates/botd/src/decisions.rs", purpose = "A task lists the items whose task the server named, and none once the task ended.")
        impl.symbol("a_command_id_makes_a_second_try_of_a_thought_or_an_answer_do_nothing_more", file = "crates/botd/tests/decisions.rs", purpose = "An answer sent under an id gets through once, and a second try under it finds the decision answered already.")
    ]
    unverified = [impl.Gap { reason = "That it refuses inside a harness session is checked by the server's role for the peer, and no test runs it from inside one. A second try under the same command id after the answer got through finds no open decision and says it is likely answered already, since the shell lists only open ones, rather than reporting the first outcome again." }]
}

impl.Bind(ref.invariant("decision_queue_is_complete")) {
    verified_by = [
        impl.file("crates/botd-domain/tests/decisions.rs", purpose = "A decision is open until it is answered or withdrawn, and ends once.")
        impl.symbol("a_decision_an_agent_raised_is_queued_counted_and_leaves_when_answered", file = "crates/botd-server/src/summary/tests.rs", purpose = "A decision is in the queue once, counts on its thread and its task, and leaves when it is answered.")
        impl.symbol("the_decisions_of_a_task_are_withdrawn_when_it_ends", file = "crates/botd-engine/tests/decisions.rs", purpose = "The questions of an ended task leave the queue.")
        impl.symbol("a_thought_the_bot_reads_and_does_not_file_needs_the_person_until_it_is_filed", file = "crates/botd-engine/tests/captures.rs", purpose = "A thought the bot read and left unfiled is an attention item until it is filed.")
        impl.symbol("a_turn_that_ran_without_its_memory_puts_an_item_in_the_queue", file = "crates/botd-engine/tests/bots.rs", purpose = "A memory server that cannot be reached is an attention item.")
        impl.symbol("a_memory_server_that_refuses_the_bots_token_says_so_in_the_item", file = "crates/botd-engine/tests/bots.rs", purpose = "A memory server that refuses the bot's credentials is an attention item that says so.")
        impl.symbol("an_item_that_needs_attention_is_listed_and_has_no_answer", file = "crates/botd/tests/decisions.rs", purpose = "The command line lists attention items with the rest of the queue.")
        impl.symbol("an_approval_is_listed_as_the_step_it_holds", file = "crates/botd/src/decisions.rs", purpose = "An approval is listed with the tool it holds, the whole step as the agent wrote it printed as words, and its two options.")
        impl.symbol("an_attention_item_is_answered_only_when_it_offers_an_option", file = "crates/botd/src/decisions.rs", purpose = "The hop-limit item, which offers ok, is answered, and an item with no option is not.")
    ]
    unverified = [impl.Gap { reason = "The kinds that are built are a harness approval, a harness question, a decision an agent raised, a capture still unfiled after its bot went idle, and a memory server that cannot be reached. A plan awaiting approval, a project command or script awaiting approval, a project awaiting trust, a harness that needs sign-in, a forced interrupt, a half-failed revert, a failed routine run, and a task still open after its bot went idle are not in the queue, because the things they come from are not built or the TUI raises them." }]
}

impl.Bind(ref.invariant("durable_decisions_outlive_processes")) {
    verified_by = [
        impl.symbol("a_decision_survives_a_restart_and_its_answer_still_reaches_the_thread", file = "crates/botd-engine/tests/decisions.rs", purpose = "A decision stays open across a restart, and an answer given after it is read by the thread.")
        impl.symbol("a_decision_is_durable_when_the_call_returns_and_its_answer_reaches_the_thread", file = "crates/botd-engine/tests/decisions.rs", purpose = "The answer reaches the thread whether or not the turn that raised the decision is running.")
        impl.symbol("a_replaced_standing_thread_asks_its_open_questions_again_on_the_new_one", file = "crates/botd-engine/tests/decisions.rs", purpose = "A question open on a standing thread that is replaced stays open on the new thread, and its answer reaches it.")
    ]
}

impl.Bind(ref.invariant("every_capture_is_filed")) {
    verified_by = [
        impl.file("crates/botd-domain/tests/captures.rs", purpose = "A capture is among the bot's unfiled captures from the commit that stores it until the bot files it.")
        impl.symbol("a_thought_handed_over_as_the_server_stops_is_read_once_after_it_restarts", file = "crates/botd-engine/tests/captures.rs", purpose = "A thought survives a restart and is read once.")
        impl.symbol("a_thought_the_bot_reads_and_does_not_file_needs_the_person_until_it_is_filed", file = "crates/botd-engine/tests/captures.rs", purpose = "A thought read and left unfiled is an attention item until it is filed.")
        impl.symbol("a_replaced_standing_thread_is_handed_the_thoughts_not_yet_filed", file = "crates/botd-engine/tests/captures.rs", purpose = "A thought the replaced standing thread did not file is handed to the new one.")
    ]
}

impl.Bind(ref.invariant("memory_never_blocks_a_turn")) {
    verified_by = [
        impl.symbol("an_interrupt_during_the_wait_for_priming_ends_the_turn_without_the_wait", file = "crates/botd-engine/tests/bots.rs", purpose = "An interrupt while the turn waits for the memory server's priming ends the turn at once.")
        impl.symbol("a_turn_does_not_wait_for_memory_that_is_not_there", file = "crates/botd-engine/tests/bots.rs", purpose = "With no memory server answering, the turn still runs, the bot is told its memory could not be reached, and the turn stays owed.")
        impl.symbol("a_slow_memory_server_does_not_put_an_item_in_the_queue", file = "crates/botd-engine/tests/bots.rs", purpose = "A memory server that is slow to prime does not stop the turn and puts no attention item in the queue.")
        impl.symbol("a_turn_that_ran_without_its_memory_puts_an_item_in_the_queue", file = "crates/botd-engine/tests/bots.rs", purpose = "A turn that ran without its memory puts an attention item in the decision queue, which has no answer.")
        impl.symbol("the_memory_item_is_raised_once_and_leaves_the_queue_when_memory_is_reached", file = "crates/botd-engine/tests/bots.rs", purpose = "A second turn without memory raises no second item, and the next turn that reaches the memory server takes the item out of the queue.")
        impl.symbol("a_turn_owed_to_memory_is_recorded_when_the_server_starts_again", file = "crates/botd-engine/tests/bots.rs", purpose = "A turn that could not be recorded is recorded after a restart, once the memory server is back.")
    ]
}

impl.Bind(ref.component("engine").operation("start_bot_turn_with_soul")) {
    code = [
        impl.symbol("shape", file = "crates/botd-engine/src/bots.rs", purpose = "Builds a bot's prompt: the soul, the instructions, the priming under a three second deadline with a note when memory was missing, then the event.")
        impl.symbol("remember_job", file = "crates/botd-engine/src/bots.rs", purpose = "Builds the episode a turn is recorded as; recording is a pending effect that retries until the memory server takes it.")
        impl.symbol("Engine::set_bots", file = "crates/botd-engine/src/bots.rs", purpose = "Declares each bot's stream, home project and standing thread, which a new thread is opened for by the effects the declaration owes, and removes a stored bot whose file is gone but not one whose file only failed to load. A bot whose file is broken keeps the declaration it had.")
    ]
    verified_by = [
        impl.symbol("a_turn_starts_with_the_soul_then_the_instructions_then_memory_then_the_event", file = "crates/botd-engine/tests/bots.rs", purpose = "The harness gets the soul, then the instructions, then the memory marked as evidence, then the event; the turn is recorded as an episode citing what the reply cited; the thread's steps carry the bot's name.")
        impl.symbol("a_missing_default_soul_is_no_soul_and_a_missing_named_soul_is_an_error", file = "crates/botd-config/tests/bots.rs", purpose = "A missing default soul file is no soul, and a missing file the soul key names is an error that names it.")
        impl.symbol("a_soul_over_the_limit_is_refused_by_name_and_never_cut", file = "crates/botd-config/tests/bots.rs", purpose = "A soul over 16,000 characters is refused with the file named and is not cut.")
        impl.symbol("what_a_turn_was_primed_with_survives_a_restart_before_it_is_remembered", file = "crates/botd-engine/tests/bots.rs", purpose = "A turn that was primed and not yet remembered is remembered with the priming it had after a restart.")
        impl.symbol("a_long_turn_is_remembered_within_what_the_memory_protocol_takes", file = "crates/botd-engine/tests/bots.rs", purpose = "A turn longer than the memory protocol's limit is cut to it, not refused.")
        impl.symbol("a_bots_directory_that_cannot_be_listed_removes_no_bot", file = "crates/botd-server/tests/wire.rs", purpose = "A bots directory that cannot be listed removes no bot, and the files are the truth again once it can.")
    ]
}

impl.Bind(ref.component("engine").state("task")) {
    code = [
        impl.symbol("BotStream", file = "crates/botd-domain/src/bot/mod.rs", purpose = "The bot's stream decides a task's phase: filing, taking up, status lines, done, failed, cancelled, subtasks and workers, and the task and phase a worker thread serves.")
        impl.symbol("Task", file = "crates/botd-domain/src/task.rs", purpose = "A task's title, brief, project, parent, journal and phase, and the worker threads of the bot that serve it.")
    ]
    verified_by = [
        impl.file("crates/botd-domain/tests/tasks.rs", purpose = "The bot stream's tasks: a submitted task is queued until the bot starts it, a report keeps a journal, a finished task takes no more reports, a parent is done only when every subtask is, failing or cancelling a task cancels what is below it, removing a bot fails its open tasks, and a worker is started once for an open task.")
        impl.file("crates/botd-protocol/tests/shell.rs", purpose = "The shell's task summaries fold by id, and a snapshot from a server before tasks reads with none.")
        impl.symbol("a_task_is_listed_as_it_is_filed_reported_and_ended", file = "crates/botd-server/src/summary/tests.rs", purpose = "The shell lists a task from the bot's events: its phase, the line it is doing, its subtasks' parent and its threads.")
        impl.symbol("a_workers_events_that_only_move_the_time_are_kept_but_not_sent", file = "crates/botd-server/src/summary/tests.rs", purpose = "A worker's events that change only when its task was last active reach the next snapshot but are not sent as a change.")
    ]
}

impl.Bind(ref.component("engine").state("inbox")) {
    code = [
        impl.symbol("InboxState", file = "crates/botd-domain/src/thread/inbox.rs", purpose = "An item is pending, in a turn, or delivered, decided on the thread's stream from the turn that carries it.")
        impl.symbol("Redelivery", file = "crates/botd-engine/src/actor/inbox.rs", purpose = "How long the thread waits before it tries an item again after a delivery failed, doubling to a limit.")
    ]
    verified_by = [
        impl.file("crates/botd-domain/tests/tasks.rs", purpose = "The inbox on the thread's stream: an item waits until a turn delivers it, items are delivered in order, an item the harness took is delivered, one whose turn never reached the harness is pending again, a queued turn that is cancelled gives its item back, and a snapshot keeps the items not yet delivered.")
        impl.symbol("a_task_filed_as_the_server_stops_is_read_once_after_it_restarts", file = "crates/botd-engine/tests/tasks.rs", purpose = "A task filed as the server stops is in the standing thread's inbox after a restart and is read once.")
    ]
}

impl.Bind(ref.component("engine").operation("submit_task")) {
    code = [
        impl.symbol("Engine::submit_task", file = "crates/botd-engine/src/tasks.rs", purpose = "Files a task on a bot's stream under a task id derived from the command id, with its first inbox item for the standing thread in the same commit. The bot is the one named or the default, and the project the one a title or an existing directory names, registered first when no project has that root.")
        impl.symbol("Engine::bot_command", file = "crates/botd-engine/src/tasks.rs", purpose = "Cancels a task of a bot. Cancelling a cancelled task commits nothing, and cancelling a finished one is refused.")
    ]
    verified_by = [
        impl.symbol("filing_the_same_command_again_files_one_task", file = "crates/botd-engine/tests/tasks.rs", purpose = "The same command filed twice files one task and one inbox item.")
        impl.symbol("a_task_names_its_project_by_title_or_path", file = "crates/botd-engine/tests/tasks.rs", purpose = "A project is found by title, oldest first, or by the directory that is its root, and a directory that is no project's root becomes one; a title or a path that names none is refused.")
        impl.symbol("a_cancelled_task_takes_no_more_workers_and_cancels_to_no_effect", file = "crates/botd-engine/tests/tasks.rs", purpose = "Cancelling a task twice commits once, and a cancelled task takes no more workers.")
        impl.symbol("a_task_is_filed_listed_read_and_cancelled_over_the_wire", file = "crates/botd-server/tests/wire.rs", purpose = "Through the wire, a task filed with no bot named goes to the default bot, a retry files no second, the shell lists it and read_task reads it, and cancelling it ends it.")
        impl.symbol("a_task_request_that_cannot_be_filed_fails_with_the_code_the_page_names", file = "crates/botd-server/tests/wire.rs", purpose = "An unknown bot, project or task, a reserved command id and an empty prompt fail with the codes the protocol page names, and nothing is filed.")
        impl.symbol("a_task_that_names_no_bot_needs_a_default_bot", file = "crates/botd-server/tests/wire.rs", purpose = "With no default bot configured, a request that names none fails with no_default_bot, and one that names a bot works.")
        impl.symbol("tasks_are_read_by_readers_and_filed_and_cancelled_by_operators", file = "crates/botd-server/src/connection.rs", purpose = "An observer may read a task, an operator may file and cancel one, and an agent may do none of them.")
    ]
    unverified = [impl.Gap { reason = "The reply lists the configured bot names but not the known projects when a project is not found. A removed bot's open tasks are failed by the stream and no engine test removes one." }]
}

impl.Bind(ref.component("engine").operation("deliver_to_thread")) {
    code = [
        impl.symbol("Actor::deliver_inbox", file = "crates/botd-engine/src/actor/inbox.rs", purpose = "When the thread is idle, commits a turn that carries its oldest pending inbox item under a command id derived from the item, so a retry after a crash commits it once. A delivery that fails is tried again after a growing wait. An item about a task that has ended, and any item of a worker whose task has ended, is dropped and never read.")
        impl.symbol("owed", file = "crates/botd-engine/src/effects.rs", purpose = "Names the effects a batch of events owes, among them an inbox item for another thread, a task taken up, a worker's result, and a worker stopped.")
    ]
    verified_by = [
        impl.symbol("a_task_is_read_by_the_standing_thread_and_marked_working", file = "crates/botd-engine/tests/tasks.rs", purpose = "The standing thread takes a filed task as a turn and the task is working once it started.")
        impl.symbol("a_task_filed_as_the_server_stops_is_read_once_after_it_restarts", file = "crates/botd-engine/tests/tasks.rs", purpose = "A task whose turn did not start before a restart is delivered after it, once.")
        impl.symbol("a_worker_runs_with_no_soul_and_its_result_reaches_the_bot", file = "crates/botd-engine/tests/tasks.rs", purpose = "A worker's last message reaches the thread that started it as an inbox item, after the worker's turn.")
        impl.symbol("messages_go_between_the_threads_of_one_bot_only", file = "crates/botd-engine/tests/tasks.rs", purpose = "A message from one thread of a bot reaches another's inbox, and none reaches a thread of another bot or a closed task's worker.")
        impl.symbol("a_replaced_standing_thread_reads_what_is_open_and_a_failing_delivery_backs_off", file = "crates/botd-engine/tests/tasks.rs", purpose = "A delivery that keeps failing waits longer each time and never loops.")
        impl.symbol("a_message_queued_before_a_task_is_cancelled_is_never_read", file = "crates/botd-engine/tests/tasks.rs", purpose = "A message waiting in a worker's inbox when its task is cancelled is dropped, and the worker starts no turn for it.")
        impl.symbol("a_result_queued_before_its_task_ended_is_not_read_afterwards", file = "crates/botd-engine/tests/tasks.rs", purpose = "A worker's result waiting in the standing thread's inbox when its task is cancelled is dropped, not read once the thread is free.")
        impl.symbol("a_result_for_a_replaced_standing_thread_reaches_the_one_that_took_its_place", file = "crates/botd-engine/tests/tasks.rs", purpose = "A worker whose parent thread was replaced has its result told to the bot's new standing thread.")
    ]
    unverified = [impl.Gap { reason = "An item is never steered into a running turn: it waits for the next turn, which is what the operation says for a harness that cannot steer. Claude Code declares no steering, and the fake's steering is not used for the inbox, so the steer path is unbuilt. Delivery when the thread's harness session is gone is the engine's ordinary resume, and no inbox test kills a session first." }]
}

impl.Bind(ref.component("engine").operation("start_worker")) {
    code = [
        impl.symbol("Engine::start_worker", file = "crates/botd-engine/src/tools/worker.rs", purpose = "Starts a worker thread for an open task of the caller's bot on the caller's profile, model and tools, with a permission mode no wider than the caller's and its prompt as its first message, under the thread that started it.")
        impl.symbol("Tokens", file = "crates/botd-engine/src/tools.rs", purpose = "Makes the token of a bot thread's session when it opens and voids it when the session closes.")
        impl.symbol("ThreadPlan", file = "crates/botd-engine/src/tools/plan.rs", purpose = "What a worker or a session runs as, resolved once for both: the preset's mode, tools, model, held steps and instructions, narrowed to the caller's own, and the text the approval shows.")
        impl.symbol("Said", file = "crates/botd-engine/src/presets.rs", purpose = "What a preset or the [ask] table says, shared by the engine and bot ask.")
    ]
    verified_by = [
        impl.symbol("a_worker_is_started_for_a_named_open_task_within_its_parents_mode", file = "crates/botd-engine/tests/tasks.rs", purpose = "A standing thread names the open task, a mode wider than its own is refused, and a task that is not its bot's or is finished is refused.")
        impl.symbol("a_worker_serves_its_own_task_and_leaves_reporting_to_the_bot", file = "crates/botd-engine/tests/tasks.rs", purpose = "A worker starts workers for its own task only.")
        impl.symbol("text_an_agent_writes_is_bounded", file = "crates/botd-engine/tests/tasks.rs", purpose = "A title, prompt, status line or brief over its limit is refused with the field and the limit named, and a title made from a prompt is cut to the limit.")
        impl.symbol("a_worker_may_message_only_its_parent_and_the_standing_thread", file = "crates/botd-engine/tests/tasks.rs", purpose = "A worker reaches the thread that started it and the bot's own thread and no other, and the same words in one turn are one message.")
        impl.symbol("a_worker_runs_with_no_soul_and_its_result_reaches_the_bot", file = "crates/botd-engine/tests/tasks.rs", purpose = "A worker has no soul and no priming, records the thread and task it serves, and its outcome becomes an inbox item for the thread that started it.")
        impl.symbol("cancelling_a_task_stops_its_workers_and_nobody_hears_of_it", file = "crates/botd-engine/tests/tasks.rs", purpose = "A cancelled task stops its workers' turns, and no result is sent for them.")
        impl.symbol("a_bot_thread_gets_a_token_that_lasts_as_long_as_its_session", file = "crates/botd-engine/tests/tasks.rs", purpose = "A bot's thread gets a token when its session opens and it stops working when the session closes; a session has none.")
        impl.symbol("a_bot_reports_on_its_task_and_starts_a_worker_through_its_tools", file = "crates/botd-server/tests/wire.rs", purpose = "Through the endpoint, a standing thread starts a worker, and the shell shows it under the task and the thread that started it.")
        impl.symbol("a_worker_started_from_a_preset_takes_its_mode_tools_and_instructions", file = "crates/botd-engine/tests/access_presets.rs", purpose = "A worker started with a preset runs in the preset's mode with its tools, is told its instructions ahead of the prompt, and holds the steps the preset names.")
        impl.symbol("a_preset_never_gives_a_worker_more_than_its_bot_or_what_botd_cannot_give", file = "crates/botd-engine/tests/access_presets.rs", purpose = "A preset with a wider mode, plan mode, a worktree or no file starts no worker.")
        impl.symbol("an_approval_for_a_preset_worker_names_what_runs_and_a_changed_preset_is_refused", file = "crates/botd-engine/tests/access_presets.rs", purpose = "The approval for a worker from a preset names the preset, the mode, the tools, the model, the held steps and the instructions, and a preset that reads otherwise when approved starts no worker.")
        impl.symbol("a_worker_a_preset_worker_starts_with_no_preset_holds_what_its_parent_holds", file = "crates/botd-engine/tests/access_presets.rs", purpose = "A worker with no preset inherits the held steps of the preset worker that started it.")
        impl.symbol("a_preset_that_names_no_mode_takes_the_default_and_never_more_than_its_bot", file = "crates/botd-engine/tests/access_presets.rs", purpose = "A preset that names no mode takes the server's default cut to its bot's mode.")
        impl.symbol("a_preset_that_runs_on_another_model_waits_for_the_person_even_when_nothing_is_held", file = "crates/botd-engine/tests/access_presets.rs", purpose = "A preset on another profile or model waits for the person and the approval names it.")
        impl.symbol("a_step_a_preset_holds_waits_for_the_person_in_that_worker", file = "crates/botd-engine/tests/access_presets.rs", purpose = "A step a preset's ask_before names waits for the person in the worker started from it and not in its bot.")
    ]
    unverified = [impl.Gap { reason = "A worker gets no worktree, because vcs is not wired in, and no profile: it runs on its caller's harness, model and tools, in the task's project or its caller's. A project outside what the caller's token covers cannot be named, so NotAllowed arises for the mode only." }]
}

impl.Bind(ref.component("engine").operation("create_subtask")) {
    code = [impl.symbol("Engine::create_subtask", file = "crates/botd-engine/src/tools/worker.rs", purpose = "Files a subtask, working at once, under an open task of the caller's bot, in the parent's project. Only the bot's standing thread may.")]
    verified_by = [
        impl.symbol("a_bot_reports_splits_and_ends_a_task_through_its_tools", file = "crates/botd-engine/tests/tasks.rs", purpose = "A standing thread splits a task, the subtask is working at once, and a parent that is finished or not the bot's is refused.")
        impl.symbol("a_subtask_holds_its_parent_open_and_failing_the_parent_ends_both", file = "crates/botd-server/tests/wire.rs", purpose = "Through the endpoint, a subtask holds its parent open and shows under it in the shell.")
    ]
}

impl.Bind(ref.component("engine").operation("report_task")) {
    code = [impl.symbol("Engine::report_task", file = "crates/botd-engine/src/tools/worker.rs", purpose = "Keeps a status line in a task's journal, or ends the task done or failed. Done is refused while a subtask is open, and failing cancels the subtasks. Only the bot's standing thread may.")]
    verified_by = [
        impl.symbol("a_bot_reports_splits_and_ends_a_task_through_its_tools", file = "crates/botd-engine/tests/tasks.rs", purpose = "A status line becomes what the task is doing, done is refused with the open subtasks named, and a finished task takes no more reports.")
        impl.symbol("a_subtask_holds_its_parent_open_and_failing_the_parent_ends_both", file = "crates/botd-server/tests/wire.rs", purpose = "Through the endpoint, failing a task cancels its subtask and ends its workers.")
        impl.symbol("a_bot_reports_on_its_task_and_starts_a_worker_through_its_tools", file = "crates/botd-server/tests/wire.rs", purpose = "Through the endpoint, a status line is what the shell shows the task doing.")
        impl.symbol("the_decisions_of_a_task_are_withdrawn_when_it_ends", file = "crates/botd-engine/tests/decisions.rs", purpose = "A task that ends, done, failed or cancelled, takes back the questions that name it, on the standing thread and on its workers, and a later answer is refused.")
    ]
}

impl.Bind(ref.component("engine").operation("list_bots")) {
    code = [impl.symbol("Engine::list_bots", file = "crates/botd-engine/src/tools/reach.rs", purpose = "Answers the caller's name and who it reports to, and each bot it may reach with what it may do with it: message, message about a task they share, hand off, escalate or oversee. A bot it may not reach is left out. Only the standing thread of a bot may.")]
    verified_by = [
        impl.symbol("the_bots_listed_show_what_the_caller_may_do_with_each", file = "crates/botd-engine/tests/access.rs", purpose = "A manager lists its reports with message, hand_off and oversee, a report lists its manager with escalate, and a bot it may not reach is not listed.")
        impl.symbol("a_bot_with_no_access_table_reaches_no_one", file = "crates/botd-engine/tests/access.rs", purpose = "A bot with no table lists no bot.")
    ]
    unverified = [impl.Gap { reason = "The answer holds the caller's name and the bot it reports to and not the whole of its access, which the file shows." }]
}

impl.Bind(ref.component("engine").operation("message_bot")) {
    code = [
        impl.symbol("Engine::message_bot", file = "crates/botd-engine/src/tools/reach.rs", purpose = "Checks the receiver against the caller's file as it is now: talk_to, a reply to a message from the receiver, or a task shared with the manager or a bot it oversees. Counts the hop, holds the step for the person when ask_before says so, and queues the message framed with who sent it on the receiver's standing thread.")
        impl.symbol("Directory", file = "crates/botd-engine/src/access.rs", purpose = "The bot files read as a tree at the moment of a request: which bots a list of names and groups means for a bot, its manager, and whom it oversees.")
    ]
    verified_by = [
        impl.symbol("a_bot_messages_the_bots_its_file_names_and_no_others", file = "crates/botd-engine/tests/access.rs", purpose = "A bot messages a bot in its talk_to once however often it asks, is refused for any other, itself and a name that is no bot, and the refusal is a step of the log.")
        impl.symbol("a_bot_may_answer_a_message_it_was_sent_and_only_that_bot", file = "crates/botd-engine/tests/access.rs", purpose = "A bot answers the bot that messaged it with reply_to, and no other bot may use that message to answer.")
        impl.symbol("a_worker_may_not_reach_another_bot", file = "crates/botd-engine/tests/access.rs", purpose = "A worker thread is refused every tool that reaches a bot.")
        impl.symbol("a_chain_of_steps_stops_at_max_hops_and_tells_the_person_once", file = "crates/botd-engine/tests/access_chain.rs", purpose = "The step that would pass max_hops is refused, raises one attention item while it is open and another once it is dismissed, and delivers nothing.")
        impl.symbol("a_step_ask_before_holds_waits_for_the_person_and_is_done_on_approval", file = "crates/botd-engine/tests/access.rs", purpose = "A message held by ask_before is an approval showing the whole message, is delivered once when approved however often it is tried, and the sender reads what came of it.")
        impl.symbol("a_denied_step_is_never_done_and_the_thread_is_told", file = "crates/botd-engine/tests/access.rs", purpose = "A denied message is never delivered, and the sender is told nothing was done.")
        impl.symbol("an_approved_step_is_checked_against_the_files_as_they_are_then", file = "crates/botd-engine/tests/access.rs", purpose = "A step approved after its sender's file was narrowed is not done, and the sender is told why.")
        impl.symbol("a_message_that_goes_out_ungated_is_never_too_long_to_approve", file = "crates/botd-engine/tests/access_gates.rs", purpose = "A message of the longest length is delivered with or without approval, and one character more is refused before it is held.")
        impl.symbol("a_call_from_a_thread_with_no_turn_follows_from_nothing_and_is_refused", file = "crates/botd-engine/tests/access_gates.rs", purpose = "A call from a thread with no turn in progress is refused and nothing is sent.")
    ]
    unverified = [impl.Gap { reason = "The receiver of a message that ask_before holds is looked up when the person approves, so a bot removed in between is a refusal the sender reads. No test removes the receiver in that gap." }]
}

impl.Bind(ref.component("engine").operation("hand_off_task")) {
    code = [
        impl.symbol("Engine::hand_off_task", file = "crates/botd-engine/src/tools/reach.rs", purpose = "Checks delegate_to and the loop rule, counts the hop, holds the step for the person when ask_before says so, and records on the caller's stream that the task was handed off. The step is derived from the call, so it is recorded once.")
        impl.symbol("Bot::hand_off", file = "crates/botd-domain/src/bot/handoff.rs", purpose = "Decides that the delegator records a hand-off, once, and refuses one from a removed bot or one with no standing thread.")
        impl.symbol("Bot::receive", file = "crates/botd-domain/src/bot/handoff.rs", purpose = "Decides that the receiver records the task with where it came from, once, and refuses a removed bot or one with no standing thread.")
        impl.symbol("Actor::handing_off", file = "crates/botd-engine/src/actor/handoff.rs", purpose = "The effect that carries a recorded hand-off to the receiving bot's stream, or ends it failed, and tells the delegator, when the receiver is gone or refuses it.")
        impl.symbol("Actor::handing_back", file = "crates/botd-engine/src/actor/handoff.rs", purpose = "The effect that carries the outcome of a received task back to the bot that handed it over.")
    ]
    verified_by = [
        impl.symbol("a_task_handed_to_a_bot_comes_back_with_its_outcome", file = "crates/botd-engine/tests/access_chain.rs", purpose = "The receiver has the task as its own with where it came from and reads it framed, the delegator's task cannot be done while it is open, a hand-back is refused as a loop, and the outcome reaches the delegator.")
        impl.symbol("a_task_is_handed_only_to_a_bot_its_file_names", file = "crates/botd-engine/tests/access_chain.rs", purpose = "A task is not handed to a bot outside delegate_to, and nothing is recorded.")
        impl.symbol("a_task_handed_over_keeps_who_handed_it_when_the_thread_is_replaced", file = "crates/botd-engine/tests/access_gates.rs", purpose = "A handed-over task that a replaced standing thread reads again still says which bot handed it over and at which step.")
        impl.file("crates/botd-domain/tests/handoff.rs", purpose = "A hand-off, a receipt and an outcome are each recorded once, a removed bot takes and hands none, a task waits for what it handed off, and a bot is never handed a task by a bot an open task of it came through.")
    ]
    unverified = [impl.Gap { reason = "The hand-off is two facts on two streams carried by effects, not one commit, because a command writes one stream. The domain tests prove that a removed receiver refuses the task. No engine test removes the receiver between the two facts to watch the effect close the hand-off and tell the delegator. Failing or cancelling the delegator's task does not cancel what it handed off." }]
}

impl.Bind(ref.component("engine").operation("escalate")) {
    code = [impl.symbol("Engine::escalate", file = "crates/botd-engine/src/tools/reach.rs", purpose = "Queues the escalation for the standing thread of the bot the caller reports to, with its hop count, holds it for the person when ask_before holds message_bot, or raises a decision for the person when the caller reports to the person.")]
    verified_by = [
        impl.symbol("a_question_goes_to_the_manager_or_to_the_person", file = "crates/botd-engine/tests/access.rs", purpose = "A report's escalation reaches its manager framed, a bot with escalate off is refused, a task that is not the bot's is refused, and a bot with no manager asks the person.")
        impl.symbol("an_escalation_to_a_bot_waits_for_the_person_when_messages_to_bots_do", file = "crates/botd-engine/tests/access_gates.rs", purpose = "An escalation to a manager waits as an approval of the tool escalate when message_bot is held and reaches the manager once when approved, and a bot that reports to the person raises a question.")
    ]
}

impl.Bind(ref.component("engine").operation("create_bot")) {
    code = [
        impl.symbol("Engine::create_bot", file = "crates/botd-engine/src/tools/create.rs", purpose = "Renders the bot file from the arguments, checks it as the loader reads it and against what the maker may hand on, refuses a name or an identity that was a bot's, holds it for the person when the maker's create_bots is ask or ask_before says so, and writes exactly the approved text through a temporary file and a hard link, never over a file.")
        impl.symbol("Directory::check_access", file = "crates/botd-engine/src/access.rs", purpose = "Says why a new bot's access would be wider than its maker's: reports_to, names in talk_to and delegate_to, escalate, oversee, sessions, create_bots and ask_before.")
    ]
    verified_by = [
        impl.symbol("a_bot_writes_another_bots_file_and_never_over_one", file = "crates/botd-engine/tests/access_make.rs", purpose = "The file is written, reads back as a bot file that reports to its maker and reaches no bot, text with quotes and newlines survives, the same call is the same file, and another is refused.")
        impl.symbol("a_bot_cannot_write_a_bot_that_outranks_it", file = "crates/botd-engine/tests/access_make.rs", purpose = "Wider oversight, bot lists its maker may not reach, groups, a manager that is not below the maker and a wider permission mode are each refused and write no file, and narrower create_bots is allowed.")
        impl.symbol("a_bot_whose_create_bots_asks_shows_the_whole_file_and_writes_it_on_approval", file = "crates/botd-engine/tests/access_make.rs", purpose = "Nothing is written until the person approves, and the approval shows the whole file.")
        impl.symbol("a_bot_never_takes_a_name_or_an_identity_that_was_a_bots_before", file = "crates/botd-engine/tests/access_make.rs", purpose = "A name of a removed bot, an id a name gives to another bot, a name with a soul file and a name with a file that does not load are each refused and write nothing.")
        impl.symbol("a_bot_file_the_person_approved_is_written_as_shown_or_not_at_all", file = "crates/botd-engine/tests/access_make.rs", purpose = "A file whose text changed because its maker's file changed after the person approved it is not written.")
        impl.symbol("the_values_of_a_new_bots_file_are_read_by_the_rule_of_their_config_key", file = "crates/botd-engine/src/tools/tests.rs", purpose = "The values an agent gives for a new bot are read by the rule of the config key they go to.")
        impl.symbol("a_file_appears_whole_and_leaves_nothing_else_behind", file = "crates/botd-engine/src/tools/create.rs", purpose = "A written file is whole and no temporary file stays.")
        impl.symbol("a_name_that_is_taken_is_never_replaced_even_by_a_file_that_is_not_a_bot", file = "crates/botd-engine/src/tools/create.rs", purpose = "A file that exists is never replaced, even by the same call racing it.")
    ]
}

impl.Bind(ref.component("engine").operation("manage_sessions")) {
    code = [
        impl.symbol("Engine::start_session", file = "crates/botd-engine/src/tools/session.rs", purpose = "Checks the bot's sessions key, resolves the project, plans the session within the bot's own access, refuses a fourth open session, holds the step for the person when start_session is in ask_before with the whole plan in the question, and otherwise opens a plain session that records the bot that opened it, as one fact on the bot's origin that the same call in the same turn repeats.")
        impl.symbol("Engine::list_sessions", file = "crates/botd-engine/src/tools/session.rs", purpose = "Lists the newest 100 plain sessions that are not archived, for a bot whose sessions is manage, and is never held by start_session.")
        impl.symbol("Engine::reach", file = "crates/botd-engine/src/tools/session.rs", purpose = "Finds the plain session a call names and refuses it, logged, unless the bot's sessions reaches it: start its own, manage any, with one sentence for a session that is not its own, one that does not exist and a thread that is not a plain session.")
        impl.symbol("Engine::read_session", file = "crates/botd-engine/src/tools/session.rs", purpose = "Reads a plain session's latest messages for a bot that reaches it, held by read_session in ask_before.")
        impl.symbol("Engine::message_session", file = "crates/botd-engine/src/tools/session.rs", purpose = "Queues a message framed with the bot's name in a plain session's inbox, with the bot's origin, once, refuses an archived session, and holds the message for the person when the session runs wider than the bot in permission mode or tools.")
        impl.symbol("Engine::stop_session", file = "crates/botd-engine/src/tools/session.rs", purpose = "Stops a plain session's work with StopWork, and says it stopped only when the same rule that stops found something to stop.")
        impl.symbol("SessionRead::of", file = "crates/botd-domain/src/sessions.rs", purpose = "Shapes a session's latest messages, cut and budgeted, with its state and last outcome.")
        impl.symbol("Thread::state", file = "crates/botd-domain/src/thread/state.rs", purpose = "Says what a thread is doing: running, waiting for the person, queued behind a turn or a waiting message, or idle.")
        impl.symbol("Thread::has_work", file = "crates/botd-domain/src/thread/decide.rs", purpose = "Says whether a stop would change anything, by the rule that stops.")
        impl.symbol("Engine::send", file = "crates/botd-engine/src/tools/step.rs", purpose = "Queues a framed message in a thread's inbox for a bot or a session, once for the same words from the same call.")
        impl.symbol("Reader::plain_session", file = "crates/botd-store/src/read.rs", purpose = "One plain session with its project's root, archived or not.")
        impl.symbol("answer", file = "crates/botd-server/src/agent_command.rs", purpose = "Answers an agent_command request only for an agent that the server ties to a thread, through Engine::call_tool, with a wire code for each refusal.")
        impl.symbol("Reader::plain_sessions", file = "crates/botd-store/src/read.rs", purpose = "Lists plain sessions with their project's root, newest first, paged, in one query.")
        impl.symbol("Reader::open_sessions_of", file = "crates/botd-store/src/read.rs", purpose = "Counts the open sessions a bot opened.")
    ]
    verified_by = [
        impl.symbol("a_bot_with_sessions_opens_a_plain_session_that_says_who_opened_it", file = "crates/botd-engine/tests/access_sessions.rs", purpose = "A bot with sessions opens a session in the bot's permission mode and profile whose first message names the bot, and the same call in the same turn names the same session.")
        impl.symbol("a_bot_without_sessions_is_refused_and_opens_nothing", file = "crates/botd-engine/tests/access_sessions.rs", purpose = "A bot whose sessions is none is refused, naming the key.")
        impl.symbol("listing_sessions_takes_manage_and_start_is_not_enough", file = "crates/botd-engine/tests/access_sessions.rs", purpose = "Start cannot list and manage can.")
        impl.symbol("listing_sessions_is_not_held_by_start_session", file = "crates/botd-engine/tests/access_sessions.rs", purpose = "A bot with start_session in ask_before still lists sessions at once.")
        impl.symbol("a_session_needs_a_prompt_and_a_project_that_is_a_folder", file = "crates/botd-engine/tests/access_sessions.rs", purpose = "A project that is no folder, an empty prompt, a control character and a `..` part are refused before anything waits.")
        impl.symbol("a_worker_opens_no_session", file = "crates/botd-engine/tests/access_sessions.rs", purpose = "A worker may not open sessions.")
        impl.symbol("a_held_session_waits_for_the_person_and_opens_once_when_approved", file = "crates/botd-engine/tests/access_sessions.rs", purpose = "A start_session that ask_before holds opens nothing until the person approves, shows the project and the prompt, and then opens one session.")
        impl.symbol("a_denied_session_never_opens", file = "crates/botd-engine/tests/access_sessions.rs", purpose = "A denied session never opens.")
        impl.symbol("a_server_wide_hold_applies_to_a_bot_that_names_none", file = "crates/botd-engine/tests/access_sessions.rs", purpose = "[threads] ask_before holds start_session for a bot whose file does not.")
        impl.symbol("a_bot_has_at_most_three_open_sessions_and_a_held_one_counts_when_it_opens", file = "crates/botd-engine/tests/access_sessions.rs", purpose = "A fourth open session of a bot is refused and nothing waits or opens.")
        impl.symbol("the_approval_shows_the_resolved_folder_and_a_folder_that_resolves_elsewhere_is_refused", file = "crates/botd-engine/tests/access_sessions.rs", purpose = "The approval shows the resolved folder, and a folder that resolves elsewhere when it is approved opens nothing.")
        impl.symbol("a_bot_never_gives_a_bot_more_sessions_than_it_has", file = "crates/botd-engine/tests/access_sessions.rs", purpose = "A bot cannot configure another bot to wider sessions than its own.")
        impl.symbol("a_new_bot_opens_no_sessions_whatever_its_maker_may", file = "crates/botd-engine/tests/access_sessions.rs", purpose = "A bot written by create_bot has sessions none.")
        impl.symbol("plain_sessions_are_listed_with_their_project_root_and_the_bot_that_opened_them", file = "crates/botd-store/tests/reads.rs", purpose = "Plain sessions are listed newest first and paged, with their project's root and the bot that opened them, and a bot's open sessions are counted.")
        impl.symbol("the_person_runs_no_command_of_a_bots_agent", file = "crates/botd-server/tests/agent_command.rs", purpose = "An operator's agent_command request is forbidden.")
        impl.symbol("start_reaches_the_sessions_a_bot_opened_and_manage_reaches_every_one", file = "crates/botd-engine/tests/access_session_reach.rs", purpose = "Start reads its own session and is refused another's naming manage, manage reads any, none is refused naming sessions.")
        impl.symbol("a_thread_that_is_not_a_plain_session_is_never_reached", file = "crates/botd-engine/tests/access_session_reach.rs", purpose = "A bot's standing thread and a worker thread are refused as no plain session, and a worker runs none of the three.")
        impl.symbol("a_message_reaches_the_session_framed_as_from_the_bot_and_once", file = "crates/botd-engine/tests/access_session_reach.rs", purpose = "A message is framed with the bot's name, queued once, and recorded with the bot's origin by a tool.")
        impl.symbol("a_stopped_session_has_nothing_running_and_a_stop_with_nothing_to_stop_is_no_error", file = "crates/botd-engine/tests/access_session_reach.rs", purpose = "Stopping interrupts the turn, leaves the session idle, and a second stop answers stopped false.")
        impl.symbol("each_of_the_three_waits_for_the_person_and_is_done_when_approved", file = "crates/botd-engine/tests/access_session_reach.rs", purpose = "Read, message and stop each wait in the decision queue and are done when approved, the read answering the thread.")
        impl.symbol("an_approved_message_is_refused_when_the_session_was_archived_meanwhile", file = "crates/botd-engine/tests/access_session_reach.rs", purpose = "An approved message is checked again and refused for a session archived since.")
        impl.symbol("a_message_into_a_wider_session_waits_for_the_person_whatever_ask_before_says", file = "crates/botd-engine/tests/access_session_reach.rs", purpose = "A message into a session in a wider mode than the bot waits with the mode and tools named, and is done when approved.")
        impl.symbol("a_stop_after_new_work_stops_again_and_one_without_says_so", file = "crates/botd-engine/tests/access_session_reach.rs", purpose = "A stop with nothing to stop says so, and a stop after new work stops it.")
        impl.symbol("a_refusal_of_a_session_nobody_has_is_logged_like_the_others", file = "crates/botd-engine/tests/access_session_reach.rs", purpose = "Under manage, an id that is no plain session is refused and logged as an access refusal.")
        impl.symbol("an_approved_call_is_refused_when_access_was_lowered_meanwhile", file = "crates/botd-engine/tests/access_session_reach.rs", purpose = "A held stop approved after the bot's sessions went from manage to start is refused, naming the key.")
        impl.symbol("a_message_waiting_for_a_turn_makes_a_session_queued_and_a_stop_makes_it_idle", file = "crates/botd-domain/tests/sessions.rs", purpose = "A message waiting in the inbox makes a thread queued and has_work, and a stop makes it idle.")
    ]
    unverified = [impl.Gap { reason = "No test drives an agent_command request from an agent process through the server and the bot command, and the manual run did." }]
}

impl.Bind(ref.invariant("bot_reach_is_checked")) {
    verified_by = [
        impl.symbol("a_bot_messages_the_bots_its_file_names_and_no_others", file = "crates/botd-engine/tests/access.rs", purpose = "A message outside talk_to is refused, changes nothing and is a step of the log naming the key.")
        impl.symbol("a_bot_with_no_access_table_reaches_no_one", file = "crates/botd-engine/tests/access.rs", purpose = "With no table a bot may not message, hand a task to or write a bot.")
        impl.symbol("a_task_is_handed_only_to_a_bot_its_file_names", file = "crates/botd-engine/tests/access_chain.rs", purpose = "A hand-off outside delegate_to is refused.")
        impl.symbol("a_worker_may_not_reach_another_bot", file = "crates/botd-engine/tests/access.rs", purpose = "A worker acts with none of its bot's reach.")
        impl.symbol("an_approved_step_is_checked_against_the_files_as_they_are_then", file = "crates/botd-engine/tests/access.rs", purpose = "A step is checked when it is done, against the file as it is then.")
        impl.symbol("a_step_the_server_holds_for_every_bot_waits_for_the_person_whatever_a_file_says", file = "crates/botd-engine/tests/access_gates.rs", purpose = "The steps [threads] holds are added to a bot's own, and a bot file cannot lift one.")
        impl.symbol("a_bot_whose_file_cannot_be_read_keeps_its_place_and_loses_its_reach", file = "crates/botd-engine/tests/access.rs", purpose = "A bot whose file stops loading reaches no bot and writes none, whatever its last file said.")
        impl.symbol("an_access_table_is_read_and_checked", file = "crates/botd-config/tests/bots.rs", purpose = "Each key of the access table is read and an unknown name, group or value is refused.")
        impl.symbol("a_bot_with_no_access_table_reaches_no_other_bot", file = "crates/botd-config/tests/bots.rs", purpose = "A bot file with no table reads as reaching no bot.")
        impl.symbol("a_bot_without_sessions_is_refused_and_opens_nothing", file = "crates/botd-engine/tests/access_sessions.rs", purpose = "A bot whose sessions is none is refused opening and listing sessions, and nothing opens.")
        impl.symbol("a_worker_opens_no_session", file = "crates/botd-engine/tests/access_sessions.rs", purpose = "A worker thread of a bot that manages sessions is refused.")
    ]
    unverified = [impl.Gap { reason = "Reading, messaging and stopping sessions and threads that a bot did not start are not built, so none is checked. An agent cannot change an access table through any tool, and no test asks for one." }]
}

impl.Bind(ref.invariant("bot_chains_are_bounded")) {
    verified_by = [
        impl.symbol("a_chain_of_steps_stops_at_max_hops_and_tells_the_person_once", file = "crates/botd-engine/tests/access_chain.rs", purpose = "Each step counts one more than the item the turn read, and the step past max_hops is refused with an attention item.")
        impl.symbol("a_task_handed_to_a_bot_comes_back_with_its_outcome", file = "crates/botd-engine/tests/access_chain.rs", purpose = "A task is not handed back to a bot it came through.")
        impl.symbol("a_bot_never_hands_back_to_a_bot_its_open_task_came_through", file = "crates/botd-domain/tests/handoff.rs", purpose = "The bots an open task came through are found, and are none once it ends.")
        impl.symbol("a_chain_that_goes_through_a_worker_still_ends_at_max_hops", file = "crates/botd-engine/tests/access_chain.rs", purpose = "A task handed to a bot, a worker it starts and the answer that reads the worker's result all carry the same count, so the step past max_hops is refused, and one more step is allowed when the limit is one higher.")
        impl.symbol("a_restarted_thread_reads_the_work_under_way_at_the_hops_that_led_to_it", file = "crates/botd-engine/src/bots/tests.rs", purpose = "A thread that replaced the standing thread reads its open work at the counts of that work.")
        impl.symbol("a_call_from_a_thread_with_no_turn_follows_from_nothing_and_is_refused", file = "crates/botd-engine/tests/access_gates.rs", purpose = "A call with no turn in progress has no count to follow from and is refused.")
    ]
}

impl.Bind(ref.invariant("created_bots_never_exceed_their_maker")) {
    verified_by = [
        impl.symbol("a_bot_cannot_write_a_bot_that_outranks_it", file = "crates/botd-engine/tests/access_make.rs", purpose = "A new bot that would outrank its maker is refused and writes no file.")
        impl.symbol("a_bot_writes_another_bots_file_and_never_over_one", file = "crates/botd-engine/tests/access_make.rs", purpose = "A new bot reports to its maker and reaches no bot unless named.")
        impl.symbol("a_new_bot_holds_every_step_for_approval_that_its_maker_holds", file = "crates/botd-engine/tests/access_make.rs", purpose = "A new bot keeps every step its maker holds for approval, whether or not it asks for a list.")
    ]
    unverified = [impl.Gap { reason = "A new bot's talk_to and delegate_to take names only, which is narrower than the claim, and its sessions is always none." }]
}

impl.Bind(ref.invariant("handed_off_work_returns")) {
    verified_by = [
        impl.file("crates/botd-domain/tests/handoff.rs", purpose = "A task waits for what it handed off, and the outcome is recorded once.")
        impl.symbol("a_task_handed_to_a_bot_comes_back_with_its_outcome", file = "crates/botd-engine/tests/access_chain.rs", purpose = "The outcome of a handed-off task is an inbox item for the bot that handed it over, and its task can then be done.")
    ]
    unverified = [impl.Gap { reason = "The delegator's list of handed-off tasks is on its stream and is not shown in a task's summary. A hand-off that its receiver cannot take is closed as failed by an effect that no engine test reaches." }]
}

impl.Bind(ref.invariant("bot_tree_has_no_loops")) {
    verified_by = [
        impl.symbol("a_reporting_line_that_names_no_bot_or_closes_a_loop_makes_the_file_unusable", file = "crates/botd-config/tests/bots.rs", purpose = "A reports_to that names no bot or closes a loop makes the file unusable and names the bots.")
        impl.symbol("a_manager_whose_file_does_not_load_is_still_a_manager", file = "crates/botd-config/tests/bots.rs", purpose = "A manager with a broken file still counts as a bot that exists.")
        impl.symbol("a_group_name_is_not_a_bot_name", file = "crates/botd-config/tests/bots.rs", purpose = "A file named for a group is not used, so a group never names one bot.")
        impl.symbol("a_reporting_loop_through_a_file_that_cannot_be_read_is_cut_at_that_file", file = "crates/botd-engine/tests/access.rs", purpose = "A loop that a file that cannot be read closes is cut at that file's line, so the readable file keeps its manager and gains no team.")
    ]
}

impl.Bind(ref.component("server").operation("serve_agent_tools")) {
    code = [
        impl.symbol("Endpoint", file = "crates/botd-server/src/agent_tools.rs", purpose = "Binds a port on 127.0.0.1 before the engine starts, answers MCP over HTTP at /mcp, and refuses a request whose bearer token is not a thread's open session.")
        impl.symbol("AgentTool", file = "crates/botd-engine/src/tools.rs", purpose = "The twelve tools, with the input schema each takes from the struct that reads its arguments. The endpoint lists them from here, and the engine checks once, whichever the tool, that the thread the token names may call it: a worker is offered the four it may.")
    ]
    verified_by = [
        impl.symbol("the_tool_endpoint_checks_the_token_the_request_and_the_message", file = "crates/botd-server/tests/wire.rs", purpose = "No token or a wrong one is 401, a wrong path 404, GET 405, an oversize body 413, and each JSON-RPC message gets the answer the page gives it.")
        impl.symbol("a_worker_has_the_tools_a_worker_may_call", file = "crates/botd-server/tests/wire.rs", purpose = "A worker's token lists and may call four tools, and a tool only a standing thread may call is refused.")
        impl.symbol("a_new_connection_is_closed_while_every_place_is_taken", file = "crates/botd-server/src/agent_tools.rs", purpose = "The endpoint serves a fixed number of connections at once and closes a new one while they are all taken, and serves the next when one is let go.")
        impl.symbol("a_connection_that_is_slow_to_send_its_headers_is_closed", file = "crates/botd-server/src/agent_tools.rs", purpose = "A connection that says nothing, or stops in the middle of its headers, is closed.")
        impl.symbol("a_body_that_is_slow_to_arrive_is_answered_408", file = "crates/botd-server/src/agent_tools.rs", purpose = "A body that takes more than the limit to arrive is answered 408.")
        impl.symbol("a_bot_reports_on_its_task_and_starts_a_worker_through_its_tools", file = "crates/botd-server/tests/wire.rs", purpose = "A standing thread's token lists its twelve tools, and a call that is not well formed is refused with the argument named.")
    ]
    unverified = [impl.Gap { reason = "Twelve of the tools exist: start_worker, message_thread, raise_decision, withdraw_decision, create_subtask, report_task, file_capture, list_bots, message_bot, hand_off_task, escalate and create_bot. The artifact, search, script, session and thread-oversight tools arrive with what they act on. That a refused token does not fail the agent's turn was seen with a real Claude Code, which connects, lists the tools and goes on, but no test runs it." }]
}

impl.Bind(ref.interface("agent_tools")) {
    verified_by = [
        impl.symbol("the_tool_endpoint_checks_the_token_the_request_and_the_message", file = "crates/botd-server/tests/wire.rs", purpose = "The transport and the JSON-RPC answers the page specifies.")
        impl.symbol("the_endpoint_is_an_http_server_whose_header_names_the_token_variable", file = "crates/botd-harness-claude/src/cli.rs", purpose = "Claude Code is given the endpoint's URL and an Authorization header that names the token's environment variable, and its tools run without asking.")
    ]
}

impl.Bind(ref.component("cli").operation("run")) {
    code = [impl.symbol("hand_over", file = "crates/botd/src/tasks.rs", purpose = "bot run: reads the prompt from the words or standard input, names the bot and the project, files the task, prints its id, and with --wait stays attached.")
        impl.symbol("follow", file = "crates/botd/src/tasks.rs", purpose = "bot run --wait: prints each status line as the bot reports it, tells each decision the task waits on, and ends by the outcome. A note is not a status line.")
    ]
    verified_by = [
        impl.symbol("a_task_is_handed_over_listed_read_and_cancelled_from_the_command_line", file = "crates/botd/tests/tasks.rs", purpose = "bot run prints the task's id and says which bot took it.")
        impl.symbol("waiting_prints_what_the_bot_reports_and_ends_by_the_outcome", file = "crates/botd/tests/tasks.rs", purpose = "--wait prints the status lines and the summary and exits 0 for a done task, and exits 1 with the reason for a failed or a cancelled one.")
        impl.symbol("the_bot_and_the_project_are_named_as_the_page_says", file = "crates/botd/tests/tasks.rs", purpose = "A project is named by a path or a title, an unknown bot, project or path fails with its name, and no prompt is refused.")
        impl.symbol("waiting_prints_a_line_the_bot_says_twice_each_time_it_says_it", file = "crates/botd/tests/tasks.rs", purpose = "--wait prints a status line each time the bot reports it, a repeat included, and a task is named by its id in either case.")
        impl.symbol("text_an_agent_wrote_is_printed_with_its_control_characters_as_spaces", file = "crates/botd/src/tasks.rs", purpose = "The titles, status lines, briefs, summaries and reasons an agent writes print with control characters as spaces, so they cannot move the cursor or retitle the window.")
        impl.symbol("a_decision_is_told_listed_and_answered_from_the_command_line", file = "crates/botd/tests/decisions.rs", purpose = "--wait tells a decision its task waits on, as it is raised, with what the agent wrote printed as words.")
        impl.symbol("a_note_is_shown_by_bot_task_and_is_not_progress", file = "crates/botd/tests/decisions.rs", purpose = "A note on a task is shown by bot task as a note, and --wait does not print it as a status line.")
    ]
    unverified = [impl.Gap { reason = "A project cannot come from matching the current repository's remote, and a host other than the local one is not reached, so a path means a path on this machine. bot run takes no command id, so after a dropped connection the retry is a new task, though the server files one task for the same command id." }]
}

impl.Bind(ref.component("cli").operation("tasks")) {
    code = [
        impl.symbol("list", file = "crates/botd/src/tasks.rs", purpose = "bot tasks: the open tasks, or all with --all, of every bot or one, as a tree with what each is doing, or as JSON.")
        impl.symbol("show", file = "crates/botd/src/tasks.rs", purpose = "bot task: one task in full, with its journal, subtasks and threads, as JSON with --json, or cancelled with --cancel.")
    ]
    verified_by = [
        impl.symbol("a_task_is_handed_over_listed_read_and_cancelled_from_the_command_line", file = "crates/botd/tests/tasks.rs", purpose = "bot tasks lists a task with its bot, title and what it is doing, bot task reads it in full and as JSON, and --cancel ends it.")
        impl.symbol("subtasks_and_workers_are_shown_under_what_started_them", file = "crates/botd/tests/tasks.rs", purpose = "A subtask is indented under its parent, and a worker is listed under its task.")
        impl.symbol("tasks_made_together_are_shown_with_enough_digits_to_name_each", file = "crates/botd/tests/tasks.rs", purpose = "Tasks whose ids start alike are listed with enough digits that bot task names each one.")
    ]
    unverified = [impl.Gap { reason = "Search, attaching an artifact, and archiving or unarchiving are not built. Artifacts are not shown, because none exist." }]
}

impl.Bind(ref.invariant("handoff_is_durable_before_acknowledged")) {
    verified_by = [
        impl.symbol("a_task_filed_as_the_server_stops_is_read_once_after_it_restarts", file = "crates/botd-engine/tests/tasks.rs", purpose = "A task whose turn had not started when the server stopped is read once after the restart.")
        impl.symbol("filing_the_same_command_again_files_one_task", file = "crates/botd-engine/tests/tasks.rs", purpose = "A retried handoff files one task.")
        impl.symbol("a_task_is_filed_listed_read_and_cancelled_over_the_wire", file = "crates/botd-server/tests/wire.rs", purpose = "Over the wire, a retry under the same command id answers the same task and files no second.")
        impl.file("crates/botd-domain/tests/tasks.rs", purpose = "The task and its inbox item are decided on one stream, so one commit holds both, and the inbox keeps the items not yet delivered.")
    ]
    unverified = [impl.Gap { reason = "No test kills the server between the commit and the answer, so the claim that the acknowledgement follows the commit rests on the engine answering after its commit returns. The crash tests cover threads, not the bot stream." }]
}

impl.Bind(ref.invariant("work_is_traceable_to_a_task")) {
    verified_by = [
        impl.symbol("a_worker_is_started_once_for_an_open_task_and_found_by_its_thread", file = "crates/botd-domain/tests/tasks.rs", purpose = "A worker thread is recorded once, for one open task of the bot, and found by its thread.")
        impl.symbol("a_worker_is_created_with_the_message_it_starts_from", file = "crates/botd-domain/tests/tasks.rs", purpose = "A worker thread carries its bot, its task and the thread that started it from its first event.")
        impl.symbol("a_workers_decisions_and_activity_reach_its_tasks_summary", file = "crates/botd-server/src/summary/tests.rs", purpose = "A worker thread's summary names its task and parent, and its task's summary lists it.")
        impl.symbol("the_standing_threads_decisions_count_while_it_works_the_task", file = "crates/botd-server/src/summary/tests.rs", purpose = "A task needs the user while the bot's standing thread has a decision open in a turn that reads it, and not after the task ends.")
        impl.symbol("a_worker_runs_with_no_soul_and_its_result_reaches_the_bot", file = "crates/botd-engine/tests/tasks.rs", purpose = "A worker records the task it serves and the thread that started it.")
    ]
    unverified = [impl.Gap { reason = "A task's artifacts and open decisions are not built, and a thread an agent starts through a tool other than start_worker does not exist yet." }]
}

impl.Bind(ref.invariant("parent_finishes_after_subtasks")) {
    verified_by = [
        impl.symbol("a_task_is_done_only_when_every_subtask_is", file = "crates/botd-domain/tests/tasks.rs", purpose = "A task is refused done while a subtask is queued or working, and done once each is done, failed or cancelled.")
        impl.symbol("a_subtask_needs_an_open_parent", file = "crates/botd-domain/tests/tasks.rs", purpose = "A subtask is filed under an open task of the same bot only.")
        impl.symbol("failing_a_task_cancels_every_open_task_below_it", file = "crates/botd-domain/tests/tasks.rs", purpose = "Failing a task cancels every open task below it, at any depth.")
        impl.symbol("cancelling_a_task_cancels_its_subtasks_and_holds_when_repeated", file = "crates/botd-domain/tests/tasks.rs", purpose = "Cancelling a task cancels its subtasks, and cancelling it again changes nothing.")
        impl.symbol("a_subtask_holds_its_parent_open_and_failing_the_parent_ends_both", file = "crates/botd-server/tests/wire.rs", purpose = "Through the endpoint, done is refused while a subtask is open and failing the parent cancels the subtask.")
    ]
}

impl.Bind(ref.invariant("tasks_finish_in_order")) {
    verified_by = [
        impl.symbol("a_task_that_starts_after_another_gets_no_worker_until_that_one_is_done", file = "crates/botd-domain/tests/order.rs", purpose = "A task that starts after another gets no worker and is not done until that task is.")
        impl.symbol("a_task_that_finishes_after_another_is_worked_on_beside_it_and_lands_second", file = "crates/botd-domain/tests/order.rs", purpose = "A task that finishes after another takes workers at once and is refused done until that task is.")
        impl.symbol("a_start_gate_covers_every_task_below_and_a_finish_gate_does_not", file = "crates/botd-domain/tests/order.rs", purpose = "The tasks below a task that waits to start wait too; the tasks below one that waits to finish do not.")
        impl.symbol("a_waiting_task_hands_off_no_part_of_itself_until_it_may_start", file = "crates/botd-domain/tests/order.rs", purpose = "A hand-off that names a task waiting to start is refused.")
        impl.symbol("links_never_join_a_task_to_itself_or_up_or_down_its_tree", file = "crates/botd-domain/tests/order.rs", purpose = "A link to the task itself, its ancestor or its subtask is refused.")
        impl.symbol("links_never_close_a_loop", file = "crates/botd-domain/tests/order.rs", purpose = "A link that closes a loop, directly or through the tree, is refused.")
        impl.symbol("a_task_that_failed_or_was_cancelled_cannot_be_waited_on", file = "crates/botd-domain/tests/order.rs", purpose = "No task can come after one that will never be done.")
        impl.symbol("tasks_in_order_start_and_finish_after_the_tasks_they_name", file = "crates/botd-engine/tests/tasks.rs", purpose = "Through the tools, the gates hold and the bot's standing thread reads when a task may finish or start.")
    ]
}

impl.Bind(ref.invariant("requests_are_never_auto_answered")) {
    verified_by = [
        impl.symbol("an_approval_waits_until_a_client_answers_it", file = "crates/botd-engine/tests/approval.rs", purpose = "An open approval stays open and unanswered at the fake for five seconds, past the interrupt timeout, and reaches the fake only after a client AnswerRequest.")
        impl.symbol("a_crash_while_waiting_on_the_user_recovers_without_answering", file = "crates/botd-engine/tests/crash.rs", purpose = "After a SIGKILL with an approval open, recovery ends the turn and marks the request expired; no request resolves as answered and the fake logs no answer.")
        impl.symbol("a_crash_while_an_answer_is_pending_does_not_answer_again", file = "crates/botd-engine/tests/crash.rs", purpose = "After a SIGKILL while the user's answer is owed to the harness, the answer stays the request's resolution and the next engine does not hand it to a harness again: the turn it belonged to is over.")
        impl.symbol("an_answer_the_harness_refuses_ends_the_turn", file = "crates/botd-engine/tests/session.rs", purpose = "An answer the harness refuses ends the turn failed rather than leave it waiting; nothing answers in its place.")
        impl.symbol("a_turn_keeps_waiting_until_its_last_request_is_resolved", file = "crates/botd-domain/tests/lifecycle.rs", purpose = "A request the harness withdraws resolves as withdrawn.")
        impl.symbol("interrupting_a_waiting_turn_finishes_it_and_expires_its_requests", file = "crates/botd-domain/tests/lifecycle.rs", purpose = "A turn that ends resolves its open requests as expired, not answered.")
    ]
}

impl.Bind(ref.component("protocol")) {
    owns = [impl.glob("crates/botd-protocol/**")]
}

impl.Bind(ref.component("server")) {
    owns = [impl.glob("crates/botd-server/**")]
}

impl.Bind(ref.component("server").operation("serve_requests")) {
    code = [
        impl.symbol("viewer", file = "crates/botd-server/src/activity.rs", purpose = "Reads the log as the admin for an operator, as the session of the thread the ledger names for an agent, and as nothing for anyone else.")
        impl.symbol("classify", file = "crates/botd-server/src/lib.rs", purpose = "Tells an agent from an operator by the harness process group, and gives the agent the thread the ledger names for that process.")
    ]
}

impl.Bind(ref.component("server").operation("report_presence")) {
    code = [
        impl.symbol("route", file = "crates/botd-server/src/notify/route.rs", purpose = "Holds presence per connection, in memory, and turns a focus older than `idle_after` into idle.")
        impl.symbol("Router", file = "crates/botd-server/src/notify/mod.rs", purpose = "Holds what each connection reported, and drops it when the connection ends.")
    ]
    verified_by = [
        impl.symbol("focus_lapses_into_idle_after_idle_after", file = "crates/botd-server/tests/notify.rs", purpose = "A focus that sends nothing for `idle_after` is not a front end in use, so the configured notifier is told.")
        impl.symbol("an_agent_has_no_presence_tool_and_an_unknown_presence_is_malformed", file = "crates/botd-server/tests/notify.rs", purpose = "An agent has no tool to report presence, and a presence value the protocol does not name is refused.")
    ]
}

impl.Bind(ref.component("server").operation("notify")) {
    code = [
        impl.symbol("Router::notify", file = "crates/botd-server/src/notify/mod.rs", purpose = "Offers a notification to the connections in use, else to registered notifiers, else runs the configured notifiers in order off the engine's path, and records each send and failure as a step.")
        impl.symbol("deliver", file = "crates/botd-server/src/notify/deliver.rs", purpose = "Delivers through `system`, `command` and `webhook`, each with a deadline, a command in a process group that is killed after it.")
        impl.symbol("notices", file = "crates/botd-server/src/notify/source.rs", purpose = "Derives notifications from what an event did to the shell, and the hub asks for none while it reads history at start.")
    ]
    verified_by = [
        impl.symbol("a_front_end_in_use_is_told_and_no_notifier_runs", file = "crates/botd-server/tests/notify.rs", purpose = "A front end in use gets the frame, one in the background gets nothing, and no notifier runs.")
        impl.symbol("without_a_front_end_in_use_the_command_notifier_gets_json_and_no_token", file = "crates/botd-server/tests/notify.rs", purpose = "With no front end in use a command notifier gets the notification as JSON on standard input.")
        impl.symbol("notifiers_are_tried_in_order_and_each_takes_only_its_events", file = "crates/botd-server/tests/notify.rs", purpose = "A notifier that lists other events is skipped, a failing one is followed by the next, and each outcome is a step.")
        impl.symbol("a_registered_notifier_takes_it_before_the_configured_ones", file = "crates/botd-server/tests/notify.rs", purpose = "A connection registered as a notifier is sent the notification before the configured notifiers run.")
        impl.symbol("a_signed_webhook_can_be_verified", file = "crates/botd-server/tests/notify.rs", purpose = "A local server receives the POST and recomputes the HMAC signature over the body.")
        impl.symbol("what_a_failing_notifier_said_is_not_in_the_activity_log", file = "crates/botd-server/tests/notify.rs", purpose = "A `notify.failed` step names the kind of notifier and not what the program printed.")
        impl.symbol("with_no_notifiers_only_front_ends_are_told_and_nothing_is_recorded", file = "crates/botd-server/tests/notify.rs", purpose = "With `notifiers = []` no step is recorded for a notification no front end took.")
        impl.symbol("a_front_end_that_shows_the_thread_is_not_told_and_nothing_is_chased", file = "crates/botd-server/tests/notify.rs", purpose = "A front end in use that shows the thread gets nothing, and no notifier runs.")
        impl.symbol("a_decision_from_before_a_start_is_not_notified_again", file = "crates/botd-server/tests/notify.rs", purpose = "What the hub folds from the log at start notifies nobody.")
    ]
}

impl.Bind(ref.component("server").config("notify")) {
    code = [impl.symbol("Notifiers", file = "crates/botd-config/src/value/notifiers.rs", purpose = "Checks the notifier list by kind: a webhook is https, or http to loopback, and a secret is a file or a variable name. The whole list is a secret value, shown redacted.")]
    verified_by = [
        impl.symbol("notifiers_are_checked_by_kind_and_never_quote_a_url_or_secret", file = "crates/botd-config/tests/load.rs", purpose = "A notifier is checked by its kind, and an error never quotes a URL or a secret.")
        impl.symbol("a_webhook_url_is_not_shown_in_the_setting_or_in_the_diff_of_a_change", file = "crates/botd-config/tests/load.rs", purpose = "A webhook URL is in neither the setting `bot config` shows nor the diff a change logs.")
    ]
}

impl.Bind(ref.invariant("notifications_never_answer")) {
    verified_by = [
        impl.symbol("without_a_front_end_in_use_the_command_notifier_gets_json_and_no_token", file = "crates/botd-server/tests/notify.rs", purpose = "The payload and the log rows hold no token.")
        impl.symbol("a_signed_webhook_can_be_verified", file = "crates/botd-server/tests/notify.rs", purpose = "The webhook body holds no token and no secret.")
    ]
}

impl.Bind(ref.component("client")) {
    owns = [impl.glob("crates/botd-client/**")]
}

impl.Bind(ref.component("memory")) {
    owns = [impl.glob("crates/botd-memory/**")]
}

impl.Bind(ref.component("tui")) {
    owns = [impl.glob("crates/botd-tui/**")]
}

impl.Bind(ref.component("tui").operation("update")) {
    code = [impl.symbol("update", file = "crates/botd-tui/src/update.rs")]
    verified_by = [
        impl.symbol("a_session_starts_from_the_picker_and_streams_its_reply", file = "crates/botd-tui/tests/ui.rs", purpose = "Keys open a draft session from the picker and send its first message as one start effect.")
        impl.symbol("a_permission_prompt_is_answered_in_place_by_key_or_tap", file = "crates/botd-tui/tests/ui.rs", purpose = "An open approval takes focus from an empty composer and is answered by a number key or a tap in the options bar.")
        impl.symbol("vim_motions_scroll_the_conversation", file = "crates/botd-tui/tests/ui.rs", purpose = "Counts, gg and G move the conversation.")
    ]
}

impl.Bind(ref.component("tui").operation("render")) {
    code = [impl.symbol("render", file = "crates/botd-tui/src/view.rs")]
    verified_by = [
        impl.symbol("at_forty_columns_every_pane_opens_from_the_options_bar", file = "crates/botd-tui/tests/ui.rs", purpose = "At 40 columns the task pane and the picker each open with one tap in the options bar.")
        impl.symbol("at_forty_columns_a_prompt_keeps_every_action_in_the_bar", file = "crates/botd-tui/tests/ui.rs", purpose = "At 40 columns an open request's answers and every action of the pane stay in the options bar.")
    ]
}

impl.Bind(ref.invariant("no_literal_colors")) {
    verified_by = [impl.symbol("nothing_is_drawn_in_a_color_of_its_own", file = "crates/botd-tui/tests/ui.rs", purpose = "Every cell of every screen drawn keeps the terminal's default foreground and background.")]
}

impl.Bind(ref.invariant("every_action_is_in_the_action_table")) {
    verified_by = [impl.symbol("the_help_screen_lists_actions_from_the_table", file = "crates/botd-tui/tests/ui.rs", purpose = "The key help is built from the table. Key dispatch and the options bar read the same table; the config loader does not yet validate `keys.*` against it.")]
}

impl.Bind(ref.component("cli")) {
    owns = [impl.glob("crates/botd/**")]
}

impl.Bind(ref.component("cli").operation("backup")) {
    code = [
        impl.symbol("make", file = "crates/botd/src/backup.rs", purpose = "bot backup: picks the folder without a trailing slash, finds the programs of the database's version, dumps with pg_dump, copies the attachments after it, and renames the folder from its temporary name and syncs the folder above.")
        impl.symbol("write_managed", file = "crates/botd/src/backup.rs", purpose = "Takes the server lock and starts the cluster, or, where the lock is held and a server answers on its socket, reaches that server's cluster, and refuses where the lock is held and none answers.")
    ]
    verified_by = [
        impl.symbol("a_backup_holds_the_dump_and_the_attachments_and_never_replaces_one", file = "crates/botd/tests/backup.rs", purpose = "A backup is an owner-only folder with database.dump and attachments/, copies a file and not a write in progress, leaves the server's folder as it was, refuses a folder that exists and one whose parent is missing, and leaves no temporary folder.")
        impl.symbol("a_backup_with_no_name_goes_under_the_data_directory_by_the_time", file = "crates/botd/tests/backup.rs", purpose = "With no name the folder is backups/botd-<UTC time>, owner-only.")
        impl.symbol("the_managed_database_is_backed_up_and_restored_with_no_server_running", file = "crates/botd/tests/backup.rs", purpose = "With no server, a backup starts the managed cluster and stops it again; with no cluster there is nothing to back up and it says so.")
        impl.symbol("a_backup_beside_a_running_server_uses_its_cluster_and_leaves_it_running", file = "crates/botd/tests/backup.rs", purpose = "With a server holding the lock, a backup dumps from the server's cluster and leaves it running.")
        impl.symbol("a_dump_restores_the_log_the_read_models_and_the_scoped_reads", file = "crates/botd-store/tests/backup.rs", purpose = "A dump restores the log, the read models and row-level security, and the roles that scope reads are made again.")
        impl.symbol("a_dump_is_one_snapshot_while_commits_land", file = "crates/botd-store/tests/backup.rs", purpose = "A dump taken while transactions commit never holds half of one.")
        impl.symbol("a_folder_named_with_a_trailing_slash_is_the_folder_and_not_one_inside_it", file = "crates/botd/tests/backup.rs", purpose = "A folder named with a trailing slash is written as that folder, and a name that is no folder is refused.")
        impl.symbol("a_backup_of_a_database_with_no_store_is_refused_and_leaves_nothing", file = "crates/botd/tests/backup.rs", purpose = "A database with no schema version is no backup, and no folder is left.")
        impl.symbol("a_held_lock_with_no_server_behind_it_is_no_server_to_back_up_beside", file = "crates/botd/tests/backup.rs", purpose = "A lock held while no server answers on its socket refuses the backup, and starts no cluster.")
        impl.symbol("a_name_in_the_attachments_that_is_no_hash_is_warned_of_and_left_out", file = "crates/botd/tests/backup.rs", purpose = "A name that is not a hash in the attachments is named in a warning and not copied.")
        impl.symbol("only_a_database_with_a_store_is_dumped", file = "crates/botd-store/tests/backup.rs", purpose = "A database with no store is refused, and one with a store is not.")
        impl.symbol("the_programs_are_the_servers_version_or_else_the_oldest_newer", file = "crates/botd-store/src/backup.rs", purpose = "For a server of the user's the pg_dump is the server's major version or else the oldest newer, and never an older one.")
        impl.symbol("the_managed_socket_is_reached_whatever_the_users_libpq_settings_say", file = "crates/botd-store/src/backup.rs", purpose = "The settings that change a libpq session are taken out of the environment of a program that reaches the managed socket, and not of one that reaches the user's server.")
        impl.symbol("a_folder_is_copied_whole_without_touching_the_source", file = "crates/botd-store/tests/attachments.rs", purpose = "The attachments are copied from a live folder without removing its temporary files, and a folder that is not there holds nothing.")
        impl.symbol("a_name_that_is_not_a_hash_is_left_out_and_named", file = "crates/botd-store/tests/attachments.rs", purpose = "A name in the folder that is not 64 lowercase hex digits is not copied and is named in the result.")
        impl.symbol("a_cluster_a_server_runs_is_dumped_by_another_process_without_leaking_its_password", file = "crates/botd-store/tests/cluster.rs", purpose = "A process that did not start the cluster reaches it by its socket and password file, dumps it with the programs of its version, and neither the dump nor an error holds the password.")
    ]
    unverified = [impl.Gap { reason = "Attachments are copied after the dump, and a file the activity log prune removes in between is missing from the backup while the dump still links it. Nothing holds the prune back during a backup." }]
}

impl.Bind(ref.component("cli").operation("restore")) {
    code = [
        impl.symbol("load", file = "crates/botd/src/backup.rs", purpose = "bot restore: takes the server lock and holds it to the end, then restores into the managed cluster it makes or the URL's database.")
        impl.symbol("restore_into_new", file = "crates/botd/src/backup.rs", purpose = "Claims the managed cluster's paths, which must hold nothing, starts a new cluster, restores into it, and removes what the claim covers when that fails.")
        impl.symbol("restore_into", file = "crates/botd/src/backup.rs", purpose = "Checks once that the database is empty, copies the attachments, then loads the dump.")
        impl.symbol("ClusterSpec::claim_new", file = "crates/botd-store/src/cluster.rs", purpose = "Refuses a data directory that holds anything and a password file that exists, and its NewCluster removes the cluster, the initdb folder and the password a failed restore made.")
    ]
    verified_by = [
        impl.symbol("a_restore_brings_back_the_tables_and_the_attachments_and_goes_over_nothing", file = "crates/botd/tests/backup.rs", purpose = "A restore loads the tables and the attachments into an empty database, and a second restore into it is refused with the data kept.")
        impl.symbol("a_restore_waits_for_the_server_and_a_folder_that_is_not_a_backup_is_refused", file = "crates/botd/tests/backup.rs", purpose = "A held server lock refuses a restore before anything changes, and so does a folder with no database.dump.")
        impl.symbol("a_restore_that_fails_removes_the_cluster_it_made_so_the_next_can_make_another", file = "crates/botd/tests/backup.rs", purpose = "A truncated dump fails the restore and leaves no cluster or password, and the whole backup then restores.")
        impl.symbol("a_restore_leaves_a_data_directory_that_holds_anything_exactly_as_it_was", file = "crates/botd/tests/backup.rs", purpose = "A data directory with a file in it, and a password file with no cluster, each refuse the restore and are left as they were.")
        impl.symbol("a_restore_takes_a_folder_whose_name_starts_with_a_dash", file = "crates/botd/tests/backup.rs", purpose = "A backup folder whose name starts with a dash is restored, as a file and not an option.")
        impl.symbol("a_new_cluster_is_claimed_over_nothing_and_removed_with_what_it_made", file = "crates/botd-store/tests/cluster.rs", purpose = "A claim over nothing or an empty directory succeeds, and removing it takes the cluster, the initdb folder and the password.")
        impl.symbol("a_directory_that_holds_anything_or_a_password_is_in_the_way_and_left_alone", file = "crates/botd-store/tests/cluster.rs", purpose = "A data directory with a file in it, or a password file, is refused and untouched.")
        impl.symbol("a_restore_keeps_botds_functions_and_advisory_locks_from_an_agent", file = "crates/botd-store/tests/backup.rs", purpose = "After a restore no function PUBLIC may call is botd's, an agent cannot call them or take an advisory lock, and the log login has a new password.")
        impl.symbol("a_dump_loaded_by_hand_has_its_privileges_taken_away_at_the_next_open", file = "crates/botd-store/tests/backup.rs", purpose = "A dump loaded with pg_restore --no-acl has its functions open to PUBLIC until the store is opened, and closed after.")
        impl.symbol("a_file_the_folder_already_has_is_not_written_again", file = "crates/botd-store/tests/attachments.rs", purpose = "An attachment already in the folder keeps its file when the import runs again.")
        impl.symbol("a_database_that_holds_tables_is_not_restored_into", file = "crates/botd-store/tests/backup.rs", purpose = "A database with tables is refused and keeps its rows.")
        impl.symbol("a_restore_that_fails_leaves_the_database_empty", file = "crates/botd-store/tests/backup.rs", purpose = "A dump that is cut short loads nothing.")
    ]
    unverified = [impl.Gap { reason = "A backup whose attachment file does not match its name is refused after the files before it were copied, so a retry copies them again; and the restore does not check that the dump's schema is one this build opens. botd refuses a newer database when it starts." }]
}

impl.Bind(ref.component("cli").operation("session")) {
    code = [impl.symbol("session", file = "crates/botd/src/agent_session.rs", purpose = "Runs show, send or stop for an agent through one agent_command request, prints a held call as waiting, and points a person to attach and ask.")]
    verified_by = [
        impl.symbol("the_agent_reference_says_how_to_read_message_and_stop_a_session", file = "crates/botd/tests/agent_sessions.rs", purpose = "The agent reference names the three commands and the steps that hold them.")
        impl.symbol("a_person_is_pointed_to_the_ways_they_have_to_reach_a_session", file = "crates/botd/tests/agent_sessions.rs", purpose = "bot session run by a person with no server fails.")
        impl.symbol("a_person_who_runs_bot_session_with_a_server_up_is_pointed_to_attach_and_ask", file = "crates/botd/tests/session.rs", purpose = "bot session run by a person against a running server is refused and points to attach and ask.")
        impl.symbol("a_dash_reads_the_message_from_standard_input", file = "crates/botd/tests/agent_sessions.rs", purpose = "A dash for the message reads standard input.")
    ]
}

impl.Bind(ref.component("cli").operation("paths")) {
    code = [impl.symbol("paths", file = "crates/botd/src/paths.rs", purpose = "Prints the five base directories and every location of the layout from XdgPaths, as text or JSON, with the user's own database URL in place of the managed folder.")]
    verified_by = [
        impl.symbol("bot_paths_lists_every_location_under_the_resolved_directories", file = "crates/botd/tests/agent_sessions.rs", purpose = "bot paths --json lists the directories and the named locations from the environment, and text marks what is not there yet.")
        impl.symbol("bot_paths_says_when_the_database_is_the_users_own", file = "crates/botd/tests/agent_sessions.rs", purpose = "With store.database a URL, bot paths shows the URL in place of the managed folder.")
        impl.symbol("bot_paths_still_lists_the_files_when_the_configuration_does_not_load", file = "crates/botd/tests/agent_sessions.rs", purpose = "A configuration that does not load leaves bot paths printing every path.")
    ]
}

impl.Bind(ref.component("cli").operation("status")) {
    code = [impl.symbol("database", file = "crates/botd/src/status.rs", purpose = "The database section of botd status: managed or the user's own, whether it answers, its version, folder and socket or URL, and its size, or the folder's size when the managed cluster is stopped.")]
    verified_by = [
        impl.symbol("status_shows_the_users_own_database_and_no_password", file = "crates/botd/tests/backup.rs", purpose = "The user's own database shows its URL, version and size, a server that is not there shows running no and a problem, and the password in the environment is printed nowhere.")
        impl.symbol("status_shows_a_managed_database_that_is_not_running", file = "crates/botd/tests/backup.rs", purpose = "A managed database that is not running shows its folder, its socket and its size on disk, and starts nothing.")
        impl.symbol("botd_status_shows_botmemd_running_on_its_socket", file = "crates/botd/tests/session.rs", purpose = "botd status shows botmemd's unit, socket and data folder, and running only when its socket answers.")
    ]
}

impl.Bind(ref.component("cli").operation("log")) {
    code = [impl.symbol("log", file = "crates/botd/src/log.rs", purpose = "bot log: the listing and its filters, spans, show, sql, prune and follow, as one line a step or as JSON, with control characters printed as spaces.")]
    verified_by = [
        impl.symbol("bot_log_lists_the_steps_of_a_session", file = "crates/botd/tests/log.rs", purpose = "The listing of a real session, its filters, kind patterns and an empty result.")
        impl.symbol("a_listing_pages_in_both_orders_and_takes_times", file = "crates/botd/tests/log.rs", purpose = "Cursors page in both orders, times filter, and a bad time fails with its text.")
        impl.symbol("spans_show_how_long_they_ran", file = "crates/botd/tests/log.rs", purpose = "--spans prints durations and --open lists no finished span.")
        impl.symbol("show_prints_one_step_in_full_and_sql_runs_a_statement", file = "crates/botd/tests/log.rs", purpose = "show prints a row and a span, sql prints a table and JSON, and a write or a role change fails.")
        impl.symbol("follow_prints_new_steps_once", file = "crates/botd/tests/log.rs", purpose = "-f prints the last steps once, then each new one once.")
        impl.symbol("control_characters_never_reach_the_terminal", file = "crates/botd/src/log.rs", purpose = "Escape sequences and other control characters in a summary or a cell print as spaces.")
        impl.symbol("an_agent_reads_only_the_log_of_its_own_session", file = "crates/botd/tests/claude.rs", purpose = "Run from a harness process, bot log reads only that session.")
    ]
}

impl.Bind(ref.component("botmemd")) {
    owns = [impl.glob("crates/botmemd/**")]
}

impl.Bind(ref.component("memory_server_package")) {
    owns = [impl.glob("crates/botd-memory-server/**")]
}

impl.Bind(ref.invariant("origins_are_set_by_the_daemon")) {
    verified_by = [
        impl.symbol("a_forged_author_in_a_request_is_dropped_and_the_daemon_names_the_operator", file = "crates/botd-server/tests/origins.rs", purpose = "An origin, author, via or on_behalf_of a client puts in a frame or a command is ignored; the event is the operator's, on the local device.")
        impl.symbol("an_author_a_tool_call_claims_is_ignored", file = "crates/botd-engine/tests/origins.rs", purpose = "Arguments of a tool call that name an author or a chain change nothing; the bot that called is the author.")
        impl.symbol("a_message_a_person_types_names_the_person_on_their_device", file = "crates/botd-engine/tests/origins.rs", purpose = "A typed message and the thread it starts are the person's, via their device.")
        impl.symbol("a_bot_message_names_the_sending_bot_acting_for_the_person_it_answers", file = "crates/botd-engine/tests/origins.rs", purpose = "A bot's message is authored by the bot, via tool, acting for the person it answers.")
        impl.symbol("a_task_a_person_files_is_theirs_and_its_work_acts_for_them", file = "crates/botd-engine/tests/origins.rs", purpose = "A task is the person's; the daemon's and the agent's steps on it act for the person.")
        impl.symbol("an_event_keeps_its_origin_and_a_row_from_before_origins_has_none", file = "crates/botd-store/tests/activity.rs", purpose = "A committed event keeps its origin in the log, and a row from before origins reads as none.")
        impl.symbol("a_bot_is_never_named_for_the_daemon_or_the_person", file = "crates/botd-engine/tests/access_make.rs", purpose = "A bot cannot be given the daemon's name or the person's, so no bot writes as either.")
        impl.symbol("a_task_handed_from_the_person_to_alice_to_bob_keeps_the_whole_chain", file = "crates/botd-engine/tests/origins.rs", purpose = "A hand-off keeps the whole chain, and the author is in none of its own.")
        impl.symbol("a_worker_keeps_the_chain_of_the_task_it_works", file = "crates/botd-engine/tests/origins.rs", purpose = "A worker's turns act for the chain of the task it works.")
        impl.symbol("a_request_that_arrives_mid_turn_does_not_change_whom_the_turn_works_for", file = "crates/botd-engine/tests/origins.rs", purpose = "A turn's chain is fixed when it starts, and a later request does not change it.")
        impl.symbol("a_bot_file_that_would_take_the_daemons_or_the_persons_address_is_refused", file = "crates/botd-server/src/bots.rs", purpose = "A bot file named for the daemon or the person is refused.")
    ]
}

impl.Bind(ref.invariant("memory_files_are_the_record")) {
    verified_by = [
        impl.symbol("remember_writes_a_file_that_is_indexed_before_it_returns", file = "crates/botmemd/tests/daemon.rs", purpose = "A remembered memory is a Markdown file in its mind's folder, owner-only, and the next priming finds it.")
        impl.symbol("a_hand_edit_is_what_the_next_priming_shows", file = "crates/botmemd/tests/daemon.rs", purpose = "A file edited, added with no id, or removed by hand is what the next priming shows; a file that does not parse is skipped.")
        impl.symbol("a_deleted_index_is_rebuilt_from_the_files", file = "crates/botmemd/tests/daemon.rs", purpose = "Deleting index.db while botmemd runs, or while it is stopped, loses no memory.")
        impl.symbol("a_cited_memory_outranks_an_equal_uncited_one", file = "crates/botmemd/tests/daemon.rs", purpose = "Cited refs are resolved against the priming log and written into the episode's front matter as cited_ids, from which the ranking reads.")
    ]
}

impl.Bind(ref.component("botmemd").operation("prime")) {
    verified_by = [
        impl.symbol("the_priming_example_renders_byte_for_byte", file = "crates/botmemd/tests/block.rs", purpose = "Priming 0.6-draft's example layer renders to its exact bytes.")
        impl.symbol("budgets_leave_out_whole_memories", file = "crates/botmemd/tests/daemon.rs", purpose = "Standing stops at the first memory that does not fit; cued and recent skip it and try the next; left_out counts the rest.")
        impl.symbol("standing_is_the_same_whatever_the_event_and_unchanged_when_its_hash_is_sent", file = "crates/botmemd/tests/daemon.rs", purpose = "Standing text and hash do not depend on the event, a current hash gets unchanged alone, context_hash is the hash of the three texts, and the log holds the decision but not the event.")
        impl.symbol("a_cited_memory_outranks_an_equal_uncited_one", file = "crates/botmemd/tests/daemon.rs", purpose = "A citation raises a match above an equal one.")
        impl.symbol("the_person_gets_no_priming_and_a_call_needs_a_valid_agent", file = "crates/botmemd/tests/daemon.rs", purpose = "The person's agent gets 403 on prime and remember.")
    ]
}

impl.Bind(ref.component("botmemd").operation("remember")) {
    verified_by = [impl.symbol("remember_writes_a_file_that_is_indexed_before_it_returns", file = "crates/botmemd/tests/daemon.rs", purpose = "The file is written and indexed before the call returns.")]
}

impl.Bind(ref.component("botmemd").operation("curate")) {
    verified_by = [
        impl.symbol("forget_moves_the_file_to_forgotten", file = "crates/botmemd/tests/daemon.rs", purpose = "Forgetting moves the file to forgotten/ and the memory leaves every list and layer.")
        impl.symbol("edit_and_pin_change_the_file_and_keep_what_they_do_not_touch", file = "crates/botmemd/tests/daemon.rs", purpose = "Edits and pins rewrite the file, keep keys botmemd does not know, and pinning twice changes nothing.")
        impl.symbol("export_then_import_into_another_mind_is_idempotent", file = "crates/botmemd/tests/daemon.rs", purpose = "An export imported into another mind twice leaves the files as the first import wrote them; two files with one id answer 409 and write nothing.")
        impl.symbol("list_pages_newest_first_and_searches_best_match_first", file = "crates/botmemd/tests/daemon.rs", purpose = "Listing pages newest first, filters by kind, and searches best match first.")
    ]
}

impl.Bind(ref.component("botmemd").operation("service")) {
    verified_by = [
        impl.symbol("service_install_writes_a_user_unit_for_botd_and_botmemd", file = "crates/botd/tests/session.rs", purpose = "botd service install writes botmemd's unit too, and not when memory.server names another server.")
        impl.symbol("botd_status_shows_botmemd_running_on_its_socket", file = "crates/botd/tests/session.rs", purpose = "botd status shows botmemd's unit, socket and data folder, and running only when its socket answers; a second botmemd exits 4.")
    ]
}

impl.Bind(ref.component("engine").operation("configure")) {
    code = [
        impl.symbol("Engine::configure", file = "crates/botd-engine/src/tools/configure.rs", purpose = "Takes an agent's change as the tool `configure`, through the one command route: the caller's bot, a turn in flight, the bot's configure reach, the widening and never-for-an-agent refusals, and a hold for the person when the change touches access or anything that can run commands."),
        impl.symbol("Engine::configure_as_person", file = "crates/botd-engine/src/configure.rs", purpose = "Makes the person's change as asked, checked against the schema, written to the TOML file the person edits, and recorded as a config.changed step with its diff."),
        impl.symbol("Directory", file = "crates/botd-engine/src/access.rs", purpose = "configure_reach, check_access, configure_covers and outranks: what a bot may change, what would give any bot more than the caller has, and whether a bot has more reach than the caller."),
    ]
    verified_by = [
        impl.symbol("a_bot_with_configure_changes_a_setting_and_the_log_keeps_the_diff", file = "crates/botd-engine/tests/access_configure.rs", purpose = "A bot with configure changes a setting, the diff and the author are in the log, and the same call again changes nothing and logs nothing."),
        impl.symbol("a_bot_without_configure_is_refused_and_the_refusal_is_logged", file = "crates/botd-engine/tests/access_configure.rs", purpose = "A bot with no configure, and a bot whose configure does not reach the file, are refused, nothing is written, and each refusal is a step."),
        impl.symbol("a_change_to_access_waits_for_the_person_and_is_made_once_said_yes_to", file = "crates/botd-engine/tests/access_configure.rs", purpose = "A change to an access key is an approval holding the diff, writes nothing until the person approves, and is then written once."),
        impl.symbol("a_bot_never_widens_access_beyond_its_own", file = "crates/botd-engine/tests/access_configure.rs", purpose = "A change that gives any bot, itself included, more access than the caller has is refused and raises no decision."),
        impl.symbol("a_soul_follows_the_policy_of_the_bot_whose_soul_it_is", file = "crates/botd-engine/tests/access_configure.rs", purpose = "tell writes a soul at once, ask waits for the person, locked refuses."),
        impl.symbol("a_change_that_is_no_valid_setting_is_refused_whole", file = "crates/botd-engine/tests/access_configure.rs", purpose = "An unknown key and a value of the wrong type are refused and nothing is written."),
        impl.symbol("what_steers_the_persons_next_session_waits_for_their_yes", file = "crates/botd-engine/tests/access_configure_policy.rs", purpose = "A change to ask.run_in, ask.preset, ask.tools or a preset's instructions waits for the person, and never writes before the yes."),
        impl.symbol("a_key_is_judged_as_the_parser_reads_it", file = "crates/botd-engine/tests/access_configure_policy.rs", purpose = "A quoted or spaced spelling of a never-for-an-agent key is refused as the key it parses to."),
        impl.symbol("a_diff_never_shows_a_secret_next_to_the_change_or_removed", file = "crates/botd-config/tests/policy.rs", purpose = "A diff redacts a secret line, also on unset and as a context line."),
        impl.symbol("a_person_changes_what_an_agent_may_not", file = "crates/botd-engine/tests/access_configure.rs", purpose = "A person's change to an access key is made at once and recorded."),
        impl.symbol("a_configure_request_is_for_operators_alone_and_an_agent_uses_the_command", file = "crates/botd-server/src/connection.rs", purpose = "Only an operator sends the configure request and only an agent sends agent_command; an observer and an unknown caller send neither."),
        impl.symbol("only_an_operator_with_an_origin_is_the_person", file = "crates/botd-server/src/configure.rs", purpose = "A configure request is the person's only from an operator with an origin, and an observer or an agent changes nothing through it."),
        impl.symbol("the_persons_change_is_made_on_the_file_and_a_wrong_one_is_an_invalid_config", file = "crates/botd-server/tests/configure.rs", purpose = "The person's change over the wire is written to the file, and a value the schema refuses is an invalid_config error."),
        impl.symbol("a_preset_holds_what_bot_ask_runs_with", file = "crates/botd-engine/tests/access_configure_policy.rs", purpose = "A preset's model, model_options and plan, tui.confirm_destructive and a key binding wait for the person."),
        impl.symbol("another_bots_text_waits_unless_the_bot_is_within_the_askers_reach", file = "crates/botd-engine/tests/access_configure_policy.rs", purpose = "A change to the instructions or model of a bot below the asker with no wider access or mode is written at once; the same change to a bot beside it or with a wider mode waits for the person."),
        impl.symbol("a_soul_the_person_pointed_elsewhere_does_not_stop_other_edits", file = "crates/botd-engine/tests/access_configure_policy.rs", purpose = "Only a change that moves a soul to another file is refused; other edits to a bot whose soul points elsewhere are made."),
        impl.symbol("an_agent_that_unsets_its_marker_for_one_command_is_still_an_agent", file = "crates/botd/tests/cli.rs", purpose = "bot config set run with the marker removed and the runtime folder redirected, under a shell that has the marker, changes no file."),
        impl.symbol("a_held_server_lock_refuses_the_file_fallback_whatever_the_runtime_folder", file = "crates/botd/tests/cli.rs", purpose = "A server that holds the data directory's lock stops the file fallback although the runtime folder points elsewhere."),
        impl.symbol("a_peer_marked_as_an_agent_is_never_the_operator", file = "crates/botd-server/src/lib.rs", purpose = "A connecting process that the ledger does not know but whose environment carries the agent marker is an agent with no thread, not the operator."),
    ]
    unverified = [impl.Gap { reason = "That `bot config set` run from a real agent's shell is recognised as the agent's bot by its process was not run against a live Claude Code: the engine tests call the same path with a thread, and the manual run uses a process the daemon started." }]
}

impl.Bind(ref.invariant("access_changes_need_the_user")) {
    verified_by = [
        impl.symbol("a_change_to_access_waits_for_the_person_and_is_made_once_said_yes_to", file = "crates/botd-engine/tests/access_configure.rs", purpose = "A change to an access key waits for the person and is written only after the person approves."),
        impl.symbol("a_bot_never_widens_access_beyond_its_own", file = "crates/botd-engine/tests/access_configure.rs", purpose = "A change that would give any bot more access than the asker has is refused."),
    ]
}

impl.Bind(ref.requirement("agents_use_bot")) {
    verified_by = [
        impl.symbol("help_agent_names_every_command_the_program_has", file = "crates/botd/tests/cli.rs", purpose = "bot help --agent has a section for every command the program lists."),
        impl.symbol("a_skill_is_written_as_a_plugin_and_nothing_else", file = "crates/botd-harness-claude/src/skills.rs", purpose = "A skill is written as a plugin folder with its manifest and SKILL.md."),
        impl.symbol("skills_are_in_the_system_prompt_as_blocks_before_the_date", file = "crates/botd-harness-bitloop/src/catalog.rs", purpose = "Bitloop's harness adapter puts each skill in its system prompt as a named block."),
        impl.symbol("a_new_session_gets_the_skills_in_its_first_prompt_only", file = "crates/botd-harness-acp/tests/skills.rs", purpose = "An ACP agent gets the skills as the first block of the first prompt of a new session, and none after."),
        impl.symbol("a_resumed_session_is_not_given_the_skills_again", file = "crates/botd-harness-acp/tests/skills.rs", purpose = "A resumed ACP session is not given the skills again."),
        impl.symbol("a_new_session_gets_the_skills_ahead_of_its_first_prompt_only", file = "crates/botd-harness-pi/tests/skills.rs", purpose = "pi gets the skills ahead of the first prompt of a new session, and none after."),
        impl.symbol("a_resume_that_opened_a_fresh_session_gives_it_the_skills", file = "crates/botd-harness-pi/tests/skills.rs", purpose = "A pi resume whose session file is gone opens a fresh session and gives it the skills.")
        impl.symbol("a_prompt_pi_does_not_accept_leaves_the_skills_for_the_next", file = "crates/botd-harness-pi/tests/skills.rs", purpose = "A prompt pi refuses does not use up the skills.")
        impl.symbol("each_skill_is_a_named_block_and_blocks_are_a_paragraph_apart", file = "crates/botd-harness/tests/skills.rs", purpose = "Every adapter that has no system prompt formats the skills with the one skills_text.")
        impl.symbol("the_agent_reference_says_how_to_open_a_session_and_what_it_needs", file = "crates/botd/tests/agent_sessions.rs", purpose = "bot help --agent says how a bot opens a session and what that needs."),
    ]
    unverified = [impl.Gap { reason = "The Codex harness is not built, so its way of taking a skill is not either. No test reads a pi, ACP or botd-harness skill hand-off through the engine: each adapter's own tests prove its half." }]
}
