import ael
import ael.ref

# ---------------------------------------------------------------------------
# Bots, tasks and the decision queue (R3).
# This is the primary way botd is used: hand a prompt to a long-lived
# bot from any terminal, let it run, and answer its decisions from
# one queue. Ordinary coding threads remain first-class beside it.
# ---------------------------------------------------------------------------

# ---- Intent -----------------------------------------------------------------

ael.Requirement("one_command_handoff") {
    title = "Hand off a prompt with one command"
    statement = "`bot run <prompt>` in any terminal hands the prompt, with a project (the current directory on the server's own machine, or one named with `--project` from elsewhere), to the named bot or the default one, and returns as soon as the server has durably accepted it. The prompt can also come from standard input."
    rationale = "The user wants to start work from wherever they are without opening an interface, choosing a model or waiting."
}

ael.Requirement("long_lived_bots") {
    title = "Long-lived bots"
    statement = "A bot is a named agent the server keeps for as long as it is configured, with a memory of its own. It has a standing conversation the user can chat in at any time, it is the coordinator of every task handed to it, and it does each task by starting and directing as many threads as the task needs."
    rationale = "The user wants standing assistants they delegate to and talk with, in the manner of a personal agent, not a fresh chat per job."
}

ael.Requirement("central_decision_queue") {
    title = "One decision queue"
    statement = "Everything that waits on the user, from any bot, worker or ordinary thread, appears in one queue that can be read and answered from the TUI or the command line without opening the thread it came from."
    rationale = "With several bots running, the user's attention is the bottleneck. They need one place that says what is blocked on them."
}

ael.Requirement("ordinary_threads_stay_first_class") {
    title = "Plain sessions stay first-class"
    statement = "The user can open a plain session on a project and work with one agent directly, with no bot or task involved, from the TUI or with `bot new`, and a session's requests enter the same decision queue."
    rationale = "Direct sessions are still how focused coding is done. Orchestration is added beside them, not in place of them."
}

# ---- Invariants -------------------------------------------------------------

ael.Invariant("handoff_is_durable_before_acknowledged") {
    title = "A handoff is durable before it is acknowledged"
    statement = "`bot run` reports success only after the task is committed to the event log. From then on the task survives a server restart and stays in its bot's inbox until the bot's provider has accepted it."
    rationale = "The user walks away after the command returns. A task that was only in memory, or that a crash could drop between commit and delivery, breaks the trust the command exists to create."
    category = "consistency"
    scope = [ref.component("engine"), ref.component("cli")]
}

ael.Invariant("decision_queue_is_complete") {
    title = "The decision queue is complete"
    statement = "Everything that waits on the user is in the decision queue exactly once and leaves it when answered, withdrawn or expired. The kinds are: a provider approval, a provider question, a plan awaiting approval, a decision an agent raised, a project command awaiting approval, and attention items that have no answer but need an action (a provider that needs sign-in or has an unsupported version, an interrupt that had to be forced, a revert that half failed, and a task still open after its bot went idle with no worker running and no decision open, and a memory server that cannot be reached)."
    rationale = "A request that is visible only inside its thread is a thread silently stuck. The queue is only useful if an empty queue means nothing is waiting."
    category = "liveness"
    scope = [ref.component("engine"), ref.component("store")]
}

ael.Invariant("durable_decisions_outlive_processes") {
    title = "Bot decisions outlive processes"
    statement = "A decision a bot raises through botd is stored as an event and stays open across provider restarts and server restarts until it is answered or withdrawn. Its answer reaches the bot as a message, whether or not the turn that raised it is still running."
    rationale = "The user may answer hours later. A decision tied to a live process would be lost with it and leave the task stuck with no record of why."
    category = "liveness"
    scope = [ref.component("engine")]
}

ael.Invariant("bot_has_one_standing_thread") {
    title = "A bot has one standing thread"
    statement = "Each configured bot has a stable id in its file and exactly one current standing thread, which the engine creates when it first loads the bot. Tasks, decision answers, worker results and the user's chat messages are all delivered into it in order, one turn at a time. Renaming the file keeps the id and the thread. Changing the bot's provider instance archives the standing thread and starts a new one that is told its open tasks. Removing the file fails its open tasks with that reason."
    rationale = "One ordered inbox is what lets the bot keep context across tasks and lets the user see everything it was told. A native conversation cannot move between providers, and tasks must never be left pointing at a bot that no longer exists."
    category = "consistency"
    scope = [ref.component("engine")]
}

ael.Invariant("work_is_traceable_to_a_task") {
    title = "Every bot thread belongs to a task"
    statement = "Every thread a bot works in, other than its standing thread, belongs to exactly one task, and that task names the bot as its coordinator. Every thread an agent starts records the thread that started it and the task it was started for, and a task lists its threads, its open decisions and its outcome."
    rationale = "The user must be able to answer what is this agent doing and who asked for it, for any running agent."
    category = "consistency"
    scope = [ref.component("engine"), ref.component("domain")]
}

# ---- State ------------------------------------------------------------------

ael.State(ref.component("engine"), "bot") {
    title = "Bot stream"
    statement = "Each bot is its own event stream with its own single writer. It owns the bot's tasks: their creation, cancellation and reported outcome are decided here and nowhere else."
    form = "model"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    derived_from = ref.component("store").state("event_log")
    preserves = [ref.invariant("single_writer_per_stream")]
}

ael.State(ref.component("engine"), "task") {
    title = "Task lifecycle"
    statement = "One piece of work handed to a bot: the prompt, the project, where it came from, the bot that owns it and its outcome. Its phase is decided on the bot's stream. Its worker threads, its count of open decisions and whether it needs the user are a read model folded from the log across streams, never written by a command."
    form = "model"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    derived_from = ref.component("store").state("event_log")
    phases = ["queued", "working", "done", "failed", "cancelled"]
    transitions = [
        ael.Transition {
            from = "queued"
            to = "working"
            via = [ref.component("engine").operation("deliver_to_thread")]
            condition = "The bot's provider accepted the turn that carries the task."
        }
        ael.Transition {
            from = "working"
            to = "done"
            via = [ref.component("engine").operation("report_task")]
            condition = "The bot reported the outcome."
        }
        ael.Transition {
            from = "working"
            to = "failed"
            via = [ref.component("engine").operation("report_task"), ref.component("engine").operation("submit_task")]
            condition = "The bot reported failure, or the bot was removed."
        }
        ael.Transition {
            from = "queued"
            to = "failed"
            via = [ref.component("engine").operation("submit_task")]
            condition = "The bot was removed before it took the task."
        }
        ael.Transition {
            from = "queued"
            to = "cancelled"
            via = [ref.component("engine").operation("submit_task")]
            condition = "The user cancelled it."
        }
        ael.Transition {
            from = "working"
            to = "cancelled"
            via = [ref.component("engine").operation("submit_task")]
            condition = "The user cancelled it. Interrupting its workers and withdrawing its open decisions are pending effects."
        }
    ]
    preserves = [ref.invariant("work_is_traceable_to_a_task"), ref.invariant("single_writer_per_stream")]
}

ael.State(ref.component("engine"), "inbox") {
    title = "Thread inbox"
    statement = "For each thread, the ordered items waiting to be given to its agent: a new task, a decision answer, a worker's result, a scheduled wake, a restart notice or a message from another agent. An item is delivered when the turn that carries it reached running and the provider did not drop the prompt. Until then it is pending."
    form = "model"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    derived_from = ref.component("store").state("event_log")
    phases = ["pending", "in_turn", "delivered"]
    transitions = [
        ael.Transition {
            from = "pending"
            to = "in_turn"
            via = [ref.component("engine").operation("deliver_to_thread")]
            condition = "A turn or a steer carrying the item was committed on the thread's stream, under a command id derived from the item."
        }
        ael.Transition {
            from = "in_turn"
            to = "delivered"
            via = [ref.component("engine").operation("ingest_provider_event")]
            condition = "The provider confirmed the turn started, or echoed the steer."
        }
        ael.Transition {
            from = "in_turn"
            to = "pending"
            via = [ref.component("engine").operation("ingest_provider_event"), ref.component("engine").operation("recover")]
            condition = "The turn ended before the provider accepted the prompt, the provider dropped it, or the server restarted first."
        }
    ]
    preserves = [ref.invariant("effects_survive_crashes"), ref.invariant("handoff_is_durable_before_acknowledged")]
}

ael.State(ref.component("engine"), "decision") {
    title = "Decision lifecycle"
    statement = "One thing waiting on the user: its kind, who raised it, for which task and thread, the question, the options, and whether it lives only as long as a provider session or is durable. Each item is decided on the stream of the thread that raised it. The queue is the read model of all open items."
    form = "model"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    derived_from = ref.component("store").state("event_log")
    phases = ["open", "answered", "withdrawn", "expired"]
    transitions = [
        ael.Transition {
            from = "open"
            to = "answered"
            via = [ref.component("engine").operation("answer_decision")]
        }
        ael.Transition {
            from = "open"
            to = "withdrawn"
            via = [
                ref.component("engine").operation("raise_decision")
                ref.component("engine").operation("ingest_provider_event")
                ref.component("engine").operation("report_task")
                ref.component("engine").operation("submit_task")
            ]
            condition = "The agent that raised it no longer needs it, the condition behind an attention item cleared, or its task finished or was cancelled."
        }
        ael.Transition {
            from = "open"
            to = "expired"
            via = [ref.component("engine").operation("ingest_provider_event"), ref.component("engine").operation("recover")]
            condition = "A provider request whose session ended before it was answered. The owning agent is told on its next turn."
        }
    ]
    preserves = [ref.invariant("decision_queue_is_complete")]
}

# ---- Operations -------------------------------------------------------------

ael.Operation(ref.component("engine"), "submit_task") {
    title = "Submit or cancel a task"
    statement = "Creates a task for a bot from a prompt, a project and an origin, on the bot's stream, or cancels one. Also fails a bot's open tasks when its file is removed."
    calls = [ref.component("store").operation("commit"), ref.component("engine").operation("deliver_to_thread")]
    writes = [
        ref.component("engine").state("task")
        ref.component("engine").state("bot")
        ref.component("engine").state("inbox")
    ]
    pre = ["The command carries a unique command id, so a retried handoff creates one task."]
    post = [
        "The task and its inbox item are durable, in one commit, before the caller is answered."
        "With no bot named, the configured default receives it."
        "The project is resolved on the server: by name, or by a directory path that exists on the server. A directory that is not yet a project is registered as one."
    ]
    errors = {
        NoSuchBot = "The named bot is not configured. Nothing is created and the reply lists the configured names."
        NoDefaultBot = "None was named and no default is configured. Nothing is created."
        ProjectNotFound = "The project name is unknown, or the path does not exist on the server. Nothing is created and the reply lists known projects."
    }
    preserves = [ref.invariant("handoff_is_durable_before_acknowledged"), ref.invariant("commands_are_idempotent")]
    satisfies = [ref.requirement("one_command_handoff")]
}

ael.Operation(ref.component("engine"), "deliver_to_thread") {
    title = "Deliver into a thread's inbox"
    statement = "Gives a thread's agent its next pending inbox item, as a new turn when the thread is idle or as a steer when it is running and the provider supports steering. It serves any thread: a bot's standing thread, or a worker that raised a decision or was sent a message."
    calls = [ref.component("engine").operation("dispatch")]
    writes = [ref.component("engine").state("inbox"), ref.component("engine").state("task")]
    post = [
        "Items are given in the order they were committed."
        "Delivery is at least once into the provider and exactly once in the log: the turn that carries an item has a command id derived from the item, so a retry after a crash cannot commit it twice, but a provider that received the prompt just before a crash may see it again and is told so."
        "An item that cannot be steered into a running turn waits and starts the next turn."
        "If the thread's provider session is gone, a new one is opened and the thread resumes."
    ]
    preserves = [
        ref.invariant("bot_has_one_standing_thread")
        ref.invariant("handoff_is_durable_before_acknowledged")
        ref.invariant("effects_survive_crashes")
        ref.invariant("memory_never_blocks_a_turn")
    ]
    satisfies = [ref.requirement("long_lived_bots")]
}

ael.Operation(ref.component("engine"), "raise_decision") {
    title = "Raise or withdraw a decision"
    statement = "Records a decision an agent asks of the user through the agent tool endpoint, with a question, optional choices and the task it belongs to, or withdraws one. The tool call returns at once with the decision's id. The engine uses the same operation to open and clear attention items."
    interface = ref.interface("agent_tools")
    calls = [ref.component("store").operation("commit")]
    writes = [ref.component("engine").state("decision")]
    post = [
        "The decision is durable and in the queue before the tool call returns."
        "The agent is not blocked. It may continue other work or end its turn."
    ]
    preserves = [ref.invariant("durable_decisions_outlive_processes"), ref.invariant("decision_queue_is_complete")]
    satisfies = [ref.requirement("central_decision_queue")]
}

ael.Operation(ref.component("engine"), "answer_decision") {
    title = "Answer a decision"
    statement = "Records the user's answer to a queued item on the stream of the thread that raised it. Passing the answer on is a pending effect: a provider request is answered on its live session, and a durable decision's answer becomes an inbox item for the thread that raised it, whether that is a bot or a worker."
    calls = [
        ref.component("store").operation("commit")
        ref.component("provider_api").operation("drive_session")
        ref.component("engine").operation("deliver_to_thread")
    ]
    writes = [ref.component("engine").state("decision"), ref.component("engine").state("inbox")]
    pre = ["The caller is an operator. An agent can never answer."]
    post = [
        "The item leaves the queue for every client."
        "A second answer to the same item is rejected and changes nothing."
    ]
    errors = {
        AlreadyResolved = "The item was answered, withdrawn or expired. The reply says which."
    }
    preserves = [
        ref.invariant("decision_queue_is_complete")
        ref.invariant("requests_are_never_auto_answered")
        ref.invariant("effects_survive_crashes")
    ]
    satisfies = [ref.requirement("central_decision_queue")]
}

ael.Operation(ref.component("engine"), "start_worker") {
    title = "Start a worker thread"
    statement = "Creates a thread for an agent that asked for one through the agent tool endpoint, in a project the caller may act in, from a profile or explicit settings, and gives it its first prompt. It also mints and resolves the per-thread tokens the endpoint authenticates with."
    interface = ref.interface("agent_tools")
    calls = [ref.component("store").operation("commit"), ref.component("engine").operation("dispatch")]
    writes = [ref.component("engine").state("inbox")]
    post = [
        "The new thread records the thread that started it and the task it serves."
        "The worker's permission mode is never higher than its caller's, whatever the preset says."
        "A worker gets its own worktree unless the caller asks to share one, so reverting one worker cannot undo another's edits."
        "When the worker's turn ends, by settling or by being cancelled, its outcome becomes an inbox item for the thread that started it."
    ]
    errors = {
        NotAllowed = "The project is outside what the caller's token covers, or the requested mode is above the caller's."
    }
    preserves = [ref.invariant("work_is_traceable_to_a_task"), ref.invariant("effects_survive_crashes")]
    satisfies = [ref.requirement("long_lived_bots")]
}

ael.Operation(ref.component("engine"), "report_task") {
    title = "Report a task's progress or outcome"
    statement = "Records a status line, or a final outcome with a summary, that a bot reports for a task through the agent tool endpoint."
    interface = ref.interface("agent_tools")
    calls = [ref.component("store").operation("commit")]
    writes = [ref.component("engine").state("task"), ref.component("engine").state("bot")]
    post = ["Withdrawing a finished task's open decisions is a pending effect, so a task can finish while decisions are open."]
    preserves = [ref.invariant("work_is_traceable_to_a_task"), ref.invariant("decision_queue_is_complete")]
}

ael.Operation(ref.component("cli"), "run") {
    title = "bot run"
    statement = "Connects to the default or named host, submits the prompt as a task and exits. On the server's own machine the project defaults to the current directory. Through a bridge or TCP the directory means nothing to the server, so the project comes from `--project`, or from matching the current repository's remote against the server's projects. `--wait` stays attached and prints status lines, decisions and the outcome."
    interface = ref.interface("wire_protocol")
    effects = ["io"]
    post = [
        "It prints the task id and the bot that took it, and exits with success only after the server acknowledged the task."
        "It starts a local server when none is running and auto-start is enabled."
        "It never opens the full-screen interface."
    ]
    errors = {
        Unreachable = "No route to the host worked. Nothing was submitted and the exit status is a failure."
        OutcomeUnknown = "The connection dropped after sending. Running the command again with the printed command id cannot create a second task."
    }
    preserves = [ref.invariant("handoff_is_durable_before_acknowledged"), ref.invariant("clients_see_only_the_wire")]
    satisfies = [ref.requirement("one_command_handoff")]
}

ael.Operation(ref.component("cli"), "decide") {
    title = "bot decide"
    statement = "Lists the decision queue, and answers one item by id with a choice or free text, from the command line."
    interface = ref.interface("wire_protocol")
    effects = ["io"]
    post = ["It refuses to answer when it runs inside a provider session, because the server sees that peer as an agent."]
    preserves = [ref.invariant("clients_see_only_the_wire"), ref.invariant("requests_are_never_auto_answered")]
    satisfies = [ref.requirement("central_decision_queue")]
}

ael.Invariant("memory_never_blocks_a_turn") {
    title = "Memory never blocks a turn"
    statement = "A turn of a bot's thread starts without a priming when no memory server is configured, when it cannot be reached, or when it does not answer within its deadline, and the bot is told its memory was missing for that turn. A memory server that cannot be reached is an attention item in the decision queue. Recording a turn is a pending effect, so a turn that could not be recorded is recorded later."
    rationale = "Memory makes a bot better. It must never be the reason a bot stops working."
    category = "liveness"
    scope = [ref.component("engine"), ref.component("memory")]
}

ael.Operation(ref.component("cli"), "new") {
    title = "bot new"
    statement = "Starts a plain session on the default or named host, in the current directory's project or the one named with `--project`, with an optional first prompt from the arguments or standard input, and prints the session's id. `--attach` opens the TUI on it."
    interface = ref.interface("wire_protocol")
    effects = ["io"]
    post = [
        "It exits with success only after the server committed the session and, when one was given, its first prompt."
        "It starts a local server when none is running and auto-start is enabled."
    ]
    errors = {
        Unreachable = "No route to the host worked. Nothing was started and the exit status is a failure."
    }
    preserves = [ref.invariant("clients_see_only_the_wire"), ref.invariant("commands_are_idempotent")]
    satisfies = [ref.requirement("ordinary_threads_stay_first_class")]
}

ael.Config(ref.component("engine"), "default_bot") {
    title = "bots.default"
    statement = "The bot that receives a task when none is named."
    set_at = "dynamic"
}

# ---- Flow -------------------------------------------------------------------

ael.Flow("handoff_to_outcome") {
    title = "From one command to an outcome"
    statement = "What happens between `bot run` and a finished task."
    mode = "pipeline"
    trigger = ref.component("cli").operation("run")
    steps = [
        ael.Step(ref.component("engine").operation("submit_task")) { action = "Commit the task and acknowledge the command." }
        ael.Step(ref.component("engine").operation("deliver_to_thread")) { action = "Deliver the task into the bot's standing thread." }
        ael.Step(ref.component("engine").operation("start_worker")) { action = "The bot plans, then starts worker threads in the task's project, each recorded against the task." }
        ael.Step(ref.component("engine").operation("raise_decision")) { action = "When the bot or a worker needs the user, a decision enters the queue and the task shows as needing a decision." }
        ael.Step(ref.component("engine").operation("answer_decision")) { action = "The user answers from the queue. The answer is delivered and work continues." }
        ael.Step(ref.component("engine").operation("deliver_to_thread")) { action = "Each worker's result is delivered back to the bot when the worker's turn ends, by settling or by being cancelled." }
        ael.Step(ref.component("engine").operation("report_task")) { action = "The bot reports the outcome and the task closes." }
    ]
    satisfies = [
        ref.requirement("one_command_handoff")
        ref.requirement("long_lived_bots")
        ref.requirement("central_decision_queue")
    ]
    preserves = [
        ref.invariant("handoff_is_durable_before_acknowledged")
        ref.invariant("decision_queue_is_complete")
        ref.invariant("work_is_traceable_to_a_task")
    ]
}

# ---- Decisions --------------------------------------------------------------

ael.Decision("bots_are_provider_agents") {
    title = "A bot is a provider agent with botd's tools"
    statement = "A bot is a configured preset (provider instance, model, permission mode, instructions, home directory) running as an ordinary provider thread. What makes it a bot is its stream, its standing thread and its task tools. Every agent thread gets tools to start and message worker threads and to raise decisions. Only a standing thread can report task status and schedule its own wake-ups."
    description = "A bot's long-term memory lives in the memory server and reaches each turn as a priming. Its standing thread, kept usable by the provider's compaction, holds the current conversation, and its home directory holds files it writes."
    rationale = "The user's subscriptions are reached only through the provider CLIs. Reusing a normal thread means chat, steering, resume, compaction and approvals all work for bots with no second implementation."
    rejected_alternatives = {
        built_in_model_loop_calling_apis = "Would need API keys instead of the subscriptions the user already has, and a second agent runtime inside botd."
        orchestration_logic_in_rust = "A fixed planner cannot be chatted with or redirected, which is the point of having a bot."
        bot_as_a_special_thread_kind = "Every thread feature would need a bot variant. A role on a normal thread needs none."
    }
    motivated_by = [ref.requirement("long_lived_bots"), ref.requirement("drive_installed_agents")]
    governs = [ref.component("engine"), ref.interface("agent_tools")]
}

ael.Decision("memory_through_priming") {
    title = "Bots remember through Priming"
    statement = "Each bot is its own agent on the memory server, with its own token and grant. Before each turn of a thread the bot owns, the engine asks for a priming with the bot's token, the channel its replies are read in and the turn's prompt as the event, and puts the priming's text ahead of the prompt. After the turn settles, the engine records it with `remember`, citing the priming's decision id and the memory refs the reply named. Plain sessions get no memory."
    rationale = "A priming reaches the model every turn without the model deciding to look, and the memory server, not botd, decides what each reader may see. Mordant implements it today."
    rejected_alternatives = {
        memory_as_a_tool_only = "The model must decide to look and guess what to look for. In Mordant's own eval, a scripted model calling memory as a tool had the memories it needed in front of it in 55% of runs, against 86% with a priming."
        memory_file_in_the_home_directory = "Grows with every memory, cannot tell who will read a reply, and puts everything into every prompt."
        memory_store_inside_botd = "Would rebuild Mordant inside botd and tie every bot to one implementation."
    }
    motivated_by = [ref.requirement("bots_remember")]
    governs = [ref.component("engine"), ref.component("memory")]
}

ael.Decision("tasks_are_first_class") {
    title = "Tasks are first-class records"
    statement = "A handoff creates a task with its own id, status and outcome, separate from the messages that carry it."
    rationale = "`bot run --wait`, a task list, a per-task decision count and an outcome all need something to point at. A message in a long-lived thread has no status."
    rejected_alternatives = {
        a_task_is_just_a_message = "Nothing could say whether the work finished, and the command line could not wait for it."
        one_thread_per_task = "Loses the bot's memory across tasks and gives the user nobody standing to talk to."
    }
    motivated_by = [ref.requirement("one_command_handoff")]
    governs = [ref.component("engine"), ref.component("domain")]
}

ael.Decision("decisions_are_asynchronous_and_durable") {
    title = "Bot decisions are asynchronous and durable"
    statement = "An agent raises a decision with a tool call that returns at once. The answer arrives later as a message in its thread. Provider-native approvals and questions also enter the queue but stay bound to their live session."
    rationale = "The user answers on their own schedule, possibly after a restart. A bot that is not blocked can keep working on other tasks while one waits."
    rejected_alternatives = {
        block_the_tool_call_until_answered = "Holds a turn open for hours, dies with the provider process or a server restart, and stops the bot doing anything else."
        native_question_tools_only = "Provider questions exist only while their session lives, and differ per provider."
        per_thread_requests_without_a_queue = "The user would have to visit every thread to find what is blocked."
    }
    motivated_by = [ref.requirement("central_decision_queue"), ref.invariant("durable_decisions_outlive_processes")]
    governs = [ref.component("engine"), ref.interface("agent_tools")]
}
