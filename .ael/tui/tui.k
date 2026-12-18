import ael
import ael.ref

# ---------------------------------------------------------------------------
# Terminal UI (R2): model, update, view, input tables, terminal and Rex.
# ---------------------------------------------------------------------------

ael.Invariant("ui_state_changes_only_in_update") {
    title = "UI state changes only in update"
    statement = "The TUI holds one model value. It changes only in the update function, in response to an input event, a mirror change or a timer. Views are functions of the model and the mirror that draw and change nothing."
    rationale = "A view that mutates state or a widget that keeps its own makes behavior depend on draw order and makes the UI untestable without a terminal."
    category = "consistency"
    scope = [ref.component("tui")]
}

ael.Invariant("every_action_is_in_the_action_table") {
    title = "Every action is in the action table"
    statement = "Every user-visible action is one entry in one table with a name, a description, the contexts it applies in and its default keys. The key help screen, the context options bar, the command palette, pointer targets and the docs reference are all built from that table. The names under `keys.<context>.<action>` are validated against it: the TUI hands the table to the config loader at startup, and the config crate keeps no action list of its own."
    rationale = "An action wired straight to a key cannot be rebound, found in help, tapped on a phone or documented."
    category = "consistency"
    scope = [ref.component("tui"), ref.component("docs_site")]
}

ael.Invariant("no_literal_colors") {
    title = "No literal colors"
    statement = "The TUI draws only with the terminal's default foreground and background, the sixteen named palette colors and text attributes. It contains no RGB or indexed color value."
    rationale = "The interface must match whatever theme the user's terminal has, light or dark, and must not need a theme system of its own."
    category = "consistency"
    scope = [ref.component("tui")]
}

ael.Invariant("terminal_is_restored") {
    title = "The terminal is always restored"
    statement = "On exit, panic or a fatal signal the TUI leaves the alternate screen, disables raw mode, mouse reporting, bracketed paste and any keyboard protocol it enabled, and clears any Rex status it set."
    rationale = "A crashed full-screen program that leaves the terminal in raw mode forces the user to reset their shell."
    category = "safety"
    scope = [ref.component("tui")]
}

ael.Invariant("optional_terminal_features_degrade") {
    title = "Optional terminal features degrade"
    statement = "Every feature beyond basic cursor addressing, the sixteen colors and key input (mouse, bracketed paste, enhanced keyboard reporting, hyperlinks, synchronized output, Rex status and link opening) is used only after it was detected or enabled without error, and each has a fallback that keeps the action available."
    rationale = "botd must work in any terminal. A feature assumed present turns into garbage on screen or an action that cannot be reached."
    category = "safety"
    scope = [ref.component("tui")]
}

ael.Invariant("view_is_fixed_by_its_command") {
    title = "What an instance shows is fixed by its command"
    statement = "Each `bot` instance shows the bot, session or thread named by the command that started it, or the default bot when none was named. It never changes what it shows because of its working directory, another instance, or state saved by another instance. The user changes it only from its own picker."
    rationale = "With a tab per bot, a tab that follows another tab's choice or the folder it was opened in is the annoyance the user wants gone."
    category = "consistency"
    scope = [ref.component("tui")]
}

ael.State(ref.component("tui"), "app_model") {
    title = "Application model"
    statement = "The bot, session or thread this instance is attached to, focus (the main pane, the task pane, or an overlay such as the picker), per-pane cursor and scroll, the vim input state (count and pending motion), composer drafts per thread, the layout class for the current size, and detected terminal features."
    form = "model"
    persistence = "memory"
    access = "owner_only"
    concurrency = "single_owner"
    preserves = [ref.invariant("ui_state_changes_only_in_update"), ref.invariant("view_is_fixed_by_its_command")]
}

ael.Operation(ref.component("tui"), "update") {
    title = "Update"
    statement = "Takes the model and one event and returns the next model and a list of effects: client commands to send, subscriptions to open or close, and terminal requests."
    reads = [ref.component("client").state("mirror")]
    writes = [ref.component("tui").state("app_model")]
    effects = { forbids = ["io", "blocking"] }
    post = [
        "A key or pointer event resolves to an action through the action table and the current context."
        "The thread on screen is the only thread whose transcript and ephemeral streams are subscribed."
    ]
    preserves = [
        ref.invariant("ui_state_changes_only_in_update")
        ref.invariant("every_action_is_in_the_action_table")
        ref.invariant("clients_see_only_the_wire")
    ]
}

ael.Operation(ref.component("tui"), "attach") {
    title = "bot attach"
    statement = "Opens the TUI attached to the named bot, session or thread (`bot attach <bot>`, `--session <id>`, `--thread <id>`), or to the default bot when none is named. Plain `bot` is `bot attach` with no target."
    interface = ref.interface("wire_protocol")
    effects = ["io"]
    post = [
        "Under Rex, the tab takes the name of what it shows, and `bot attach` with the same target is registered as the block's resume command, so the tab comes back after a restart."
        "The picker's open in new tab action runs `bot attach --thread <id>` in a new Rex tab. Without Rex it opens the thread in this instance."
    ]
    preserves = [
        ref.invariant("view_is_fixed_by_its_command")
        ref.invariant("optional_terminal_features_degrade")
        ref.invariant("clients_see_only_the_wire")
    ]
    satisfies = [ref.requirement("lives_beside_terminal_tools"), ref.requirement("any_terminal_rex_first")]
}

ael.Operation(ref.component("tui"), "open_tool") {
    title = "Open an external tool"
    statement = "Runs the command the user configured for a kind of tool (diff, Git, Markdown, files or editor) in the directory of the thread on screen, its worktree when it has one, with `{file}` and `{base}` filled in. Under Rex it opens in a split on the right of the current block. Elsewhere the TUI hands the terminal to the tool and takes it back when the tool exits."
    effects = ["io"]
    post = [
        "An action whose tool is not configured, that needs Git where the directory is not a repository, or whose directory is on a server on another machine, is not shown."
        "The terminal is restored to the TUI's modes after a tool that took the screen exits, however it exits."
    ]
    preserves = [
        ref.invariant("terminal_is_restored")
        ref.invariant("optional_terminal_features_degrade")
        ref.invariant("every_action_is_in_the_action_table")
    ]
    satisfies = [ref.requirement("lives_beside_terminal_tools"), ref.requirement("any_work_not_only_code")]
}

ael.Config(ref.component("tui"), "tools") {
    title = "tools.diff, tools.git, tools.markdown, tools.files"
    statement = "The command line for each kind of external tool, such as `ydiff -s`, `lazygit` or `leaf --watch {file}`. Each is unset by default. The editor is `$VISUAL` or `$EDITOR`."
    set_at = "dynamic"
}

ael.Operation(ref.component("tui"), "render") {
    title = "Render"
    statement = "Draws the model and the mirror into the frame for the current terminal size, choosing the wide layout (the main pane with the task pane on its right) or the narrow layout (the main pane alone, with the task pane as an overlay)."
    reads = [ref.component("tui").state("app_model"), ref.component("client").state("mirror")]
    effects = { forbids = ["io", "blocking"] }
    post = [
        "At 40 columns the task pane and the picker each open with one tap in the options bar, and every action of the focused pane is in the options bar as a tap target."
        "A frame is drawn only when the model or the visible part of the mirror changed, or to turn the spinner of a working task on screen. Nothing else animates, and the spinner stops when no task on screen is working."
    ]
    preserves = [ref.invariant("no_literal_colors")]
    satisfies = [ref.requirement("usable_at_phone_width"), ref.requirement("terminal_native_client")]
}

ael.Operation(ref.component("tui"), "drive_terminal") {
    title = "Drive the terminal"
    statement = "Sets up and restores the terminal, reads input, writes frames, detects optional features, and reports program status to Rex."
    effects = ["io"]
    post = [
        "Under Rex, the pane's status shows idle, working, done, blocked on an approval or a question, or error, for the thread on screen, with a child record for each open item in the decision queue."
        "A link is opened with the rex executable under Rex, so it opens on the device that is viewing, and with the platform opener elsewhere."
        "Under Rex, tab names, resume commands, new tabs and splits go through the rex executable and the resume sequence, never through Rex code linked into botd."
    ]
    preserves = [ref.invariant("terminal_is_restored"), ref.invariant("optional_terminal_features_degrade")]
    satisfies = [ref.requirement("any_terminal_rex_first")]
}

ael.Config(ref.component("tui"), "border") {
    title = "tui.border"
    statement = "The lines drawn around the conversation, the composer, the task pane and the overlays. `none` draws no lines but keeps the same layout, so titles stay on each pane's top edge."
    set_at = "dynamic"
    values = ["rounded", "plain", "thick", "double", "none"]
    default = "rounded"
}

ael.Config(ref.component("tui"), "panes") {
    title = "tui.panes"
    statement = "How the panes sit together: `boxed` draws a box around each pane, `relaxed` the same boxes with a space around each from 80 columns, and `compact` only one line between panes."
    set_at = "dynamic"
    values = ["boxed", "relaxed", "compact"]
    default = "boxed"
}

ael.Config(ref.component("tui"), "rex") {
    title = "tui.rex"
    statement = "Whether Rex integration is used: detected from the environment and a status query (`auto`), or never (`off`)."
    set_at = "boot"
    values = ["auto", "off"]
    default = "auto"
}

ael.Decision("model_update_view") {
    title = "Model, update, view"
    statement = "The TUI is one model, one pure update function and pure views. All I/O is an effect the update function returns and a small runtime performs."
    rationale = "The whole interface can then be tested by feeding events and comparing rendered buffers, with no terminal and no server. That is how an agent-built UI stays verifiable."
    rejected_alternatives = {
        stateful_widget_tree = "State spread across widgets cannot be snapshotted or replayed, and focus handling becomes a negotiation between widgets."
        async_tasks_mutating_shared_state = "Draw results depend on task timing, which makes rendering tests flaky."
    }
    motivated_by = [ref.requirement("terminal_native_client")]
    governs = [ref.component("tui")]
}

ael.Decision("focused_layout") {
    title = "One conversation, its tasks, and a floating picker"
    statement = "The screen shows one bot or session at a time. The main pane holds its conversation and composer. A pane on the right holds the decisions waiting on the user, then a card for each task: its state, what it is doing now, and the tree of threads working on it, since a thread can start threads. On a bot's threads the cards are the bot's tasks, open ones first, each with its worker threads under the thread that started them and its subtasks under it. A plain session stands as its own task, with the threads it started and its agent's subagents as its threads. Enter on a task opens its menu: its details, its chat, or any of its threads. The conversation draws the threads and tasks its agent started, filed or messaged as a tree where it reached them. A command palette, `^x P`, finds and runs any action of the table, apart from the picker, `^x p`, that switches between bots and sessions. There is no list on the left. A picker floats over the middle of the screen to switch between bots and sessions, start a session, or jump to a decision, and a decision can be answered there without opening its thread. The last line is a context options bar. Movement inside any pane uses vim motions with counts. The composer edits as vim does, with insert, normal and visual modes, operators, text objects, a register and undo. A prefix key, ^x by default, as tmux's prefix, moves focus between panes by direction from anywhere, typing included, and the focused pane is drawn in the accent color."
    rationale = "The user wants a focused client: what they are talking to and the work it is doing, with nothing else on screen. A picker reaches everything else in two keys without a sidebar that takes width at every size, which matters most at phone width."
    rejected_alternatives = {
        left_sidebar_of_threads = "Takes width from the conversation at every size and grows with every bot and session."
        numbered_lazygit_panels = "The earlier design. Several panels compete for a screen that should show one conversation and its work."
        chat_only_single_pane = "Hides the tasks a bot is working through, which is what the user checks most."
        ex_command_line_as_the_main_interface = "The earlier TypeScript design. It hides actions behind commands to memorize and has no tap targets."
    }
    motivated_by = [
        ref.requirement("terminal_native_client")
        ref.requirement("usable_at_phone_width")
        ref.requirement("central_decision_queue")
        ref.requirement("ordinary_threads_stay_first_class")
    ]
    governs = [ref.component("tui")]
}

ael.Decision("tools_are_the_users_own") {
    title = "External tools are the user's own"
    statement = "The TUI draws no diff viewer, Git client, Markdown reader or file manager. It opens the commands the user configured, in a Rex split or by handing over the screen, and the docs suggest tools for each kind."
    rationale = "The user wants botd to live within the terminal ecosystem. Good tools exist for each job, and the user has chosen theirs."
    rejected_alternatives = {
        built_in_diff_view = "Rebuilds what ydiff, delta and difftastic do well, and is one more viewer to learn."
        embed_tools_in_a_pane = "Running another full-screen program inside the TUI needs a terminal emulator inside botd. Rex splits already do that."
    }
    motivated_by = [ref.requirement("lives_beside_terminal_tools")]
    governs = [ref.component("tui")]
}

ael.Decision("rex_by_detection") {
    title = "Rex features by detection"
    statement = "Rex support is a set of optional terminal features found at startup from the Rex environment variables and a program-status query. No Rex code is linked."
    rationale = "The same binary must run in Rex, over SSH inside Rex, and in any other terminal. Detection keeps one build and one code path with small branches at the edge."
    rejected_alternatives = {
        rex_only_build = "Breaks the requirement that any terminal works."
        rex_as_a_separate_client = "Duplicates the whole interface for a handful of escape sequences."
    }
    motivated_by = [ref.requirement("any_terminal_rex_first")]
    governs = [ref.component("tui")]
    assumes = [ref.assumption("rex_status_sequence_is_stable")]
}

ael.Assumption("rex_status_sequence_is_stable") {
    title = "Rex's program status sequence is stable"
    statement = "Rex keeps accepting program status reports on OSC 7501 with the keys verified against Rex 1.0.2, and answers the query form so support can be detected."
    if_broken = "Status reporting stops working in Rex. The TUI must treat an unanswered query as no support and stay fully usable."
}
