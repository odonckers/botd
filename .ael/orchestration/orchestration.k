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

ael.Requirement("capture_from_anywhere") {
    title = "Capture a thought from anywhere"
    statement = "`bot capture <thought>` in any terminal, or a key bound in the terminal, hands a loose thought to the named bot or the default one and returns as soon as the server has durably accepted it. The bot files it as a note on an existing task, a subtask, or a new task, and the capture records where it went."
    rationale = "The user has ideas while doing something else. Deciding which task a thought belongs to is work the coordinator can do, and stopping to do it breaks the user's focus."
}

ael.Requirement("tasks_hold_their_work") {
    title = "A task holds its work"
    statement = "A task describes itself with a title and a brief that says what to do and how to tell it is done. It can be split into subtasks to any depth. It carries the artifacts that show its progress: files such as Markdown plans and reports, pull and merge requests, branches, commits and links."
    rationale = "The user wants to see what a piece of work produced from the task itself, and any agent must be able to pick a task up cold from its record."
}

ael.Requirement("tasks_wait_on_each_other") {
    title = "Tasks can wait on each other"
    statement = "A task can name other tasks of its bot that it comes after, each with what it waits for: to start only once the other task is done, or to be worked on beside it but finish only once the other task is done. A bot, the user and any front end set and remove these links, and see what each task waits on. When a task that others wait on is done, the bot is told which tasks are now free."
    rationale = "Real work comes in order, such as a stack of pull requests where each merges after the one below it. The coordinator must be able to say so in the task record itself, so that threads run in parallel where they can and never finish out of order."
}

ael.Requirement("finished_work_stays_searchable") {
    title = "Finished work stays searchable"
    statement = "A task that has finished is archived: it leaves the active views but keeps its subtasks, journal, artifacts, outcome and threads, read-only. The user, any front end and the bot's own agents can search the archive and read any archived task."
    rationale = "Context that dies with a finished task has to be explained again. A coordinator that can research past tasks can answer what was decided and why."
}

ael.Requirement("ordinary_threads_stay_first_class") {
    title = "Plain sessions stay first-class"
    statement = "The user can open a plain session on a project and work with one agent directly, with no bot or task involved, from the TUI or with `bot new`, and a session's requests enter the same decision queue."
    rationale = "Direct sessions are still how focused coding is done. Orchestration is added beside them, not in place of them."
}

# ---- Invariants -------------------------------------------------------------

ael.Invariant("handoff_is_durable_before_acknowledged") {
    title = "A handoff is durable before it is acknowledged"
    statement = "`bot run` reports success only after the task is committed to the event log. From then on the task survives a server restart and stays in its bot's inbox until the bot's harness has accepted it."
    rationale = "The user walks away after the command returns. A task that was only in memory, or that a crash could drop between commit and delivery, breaks the trust the command exists to create."
    category = "consistency"
    scope = [ref.component("engine"), ref.component("cli")]
}

ael.Invariant("decision_queue_is_complete") {
    title = "The decision queue is complete"
    statement = "Everything that waits on the user is in the decision queue exactly once and leaves it when answered, withdrawn or expired. The kinds are: a harness approval, a harness question, a plan awaiting approval, a decision an agent raised, a project command or script awaiting approval, a project whose agent configuration awaits trust, and attention items that have no answer but need an action (a harness that needs sign-in or has an unsupported version, an interrupt that had to be forced, a revert that half failed, a routine run that failed, a task still open after its bot went idle with no worker running and no decision open, a capture still unfiled after its bot went idle, and a memory server that cannot be reached)."
    rationale = "A request that is visible only inside its thread is a thread silently stuck. The queue is only useful if an empty queue means nothing is waiting."
    category = "liveness"
    scope = [ref.component("engine"), ref.component("store")]
}

ael.Invariant("durable_decisions_outlive_processes") {
    title = "Bot decisions outlive processes"
    statement = "A decision a bot raises through botd is stored as an event and stays open across harness restarts and server restarts until it is answered or withdrawn. Its answer reaches the bot as a message, whether or not the turn that raised it is still running."
    rationale = "The user may answer hours later. A decision tied to a live process would be lost with it and leave the task stuck with no record of why."
    category = "liveness"
    scope = [ref.component("engine")]
}

ael.Invariant("bot_has_one_standing_thread") {
    title = "A bot has one standing thread"
    statement = "Each configured bot has a stable id in its file and exactly one current standing thread, which the engine creates when it first loads the bot. Tasks, decision answers, worker results and the user's chat messages are all delivered into it in order, one turn at a time. Renaming the file keeps the id and the thread. Changing the bot's profile archives the standing thread and starts a new one that is told its open tasks. Removing the file fails its open tasks with that reason."
    rationale = "One ordered inbox is what lets the bot keep context across tasks and lets the user see everything it was told. A native conversation cannot move between harnesses, and tasks must never be left pointing at a bot that no longer exists."
    category = "consistency"
    scope = [ref.component("engine")]
}

ael.Invariant("work_is_traceable_to_a_task") {
    title = "Every bot thread belongs to a task"
    statement = "Every thread a bot works in, other than its standing thread, belongs to exactly one task, and that task names the bot as its coordinator. Every thread an agent starts records the thread that started it and the task it was started for, which is the most specific subtask it serves. A task lists its subtasks, its threads, its open decisions, its artifacts and its outcome."
    rationale = "The user must be able to answer what is this agent doing and who asked for it, for any running agent."
    category = "consistency"
    scope = [ref.component("engine"), ref.component("domain")]
}

ael.Invariant("parent_finishes_after_subtasks") {
    title = "A parent task finishes after its subtasks"
    statement = "A task can be reported done only when every subtask is done, failed or cancelled. Cancelling or failing a task cancels its open subtasks. A subtask belongs to the same bot as its parent, and its parent can never be one of its own subtasks."
    rationale = "A parent marked done with live subtasks under it would tell the user the work is over while agents still work on it."
    category = "consistency"
    scope = [ref.component("engine"), ref.component("domain")]
}

ael.Invariant("tasks_finish_in_order") {
    title = "Tasks start and finish in the order they name"
    statement = "A task that starts after another has no worker thread, and hands off no part of itself, until that task is done, and the same holds for every task below it. A task that finishes after another can be reported done only once that task is done. Links join tasks of one bot, never a task and its own ancestor or subtask, and never form a loop. A task the link names that fails or is cancelled leaves the waiting task waiting, and tells its bot, which decides what happens next."
    rationale = "An order the daemon does not hold is only a note. A loop, or a link to a task that can no longer be done, would leave work stuck with nothing to say why."
    category = "consistency"
    scope = [ref.component("engine"), ref.component("domain")]
}

ael.Invariant("archive_keeps_everything") {
    title = "Archiving keeps everything"
    statement = "Archiving a task changes only where it is shown. Its events stay in the log, its subtasks, journal, artifacts, outcome and threads stay readable, and nothing new can be written to it except to unarchive it. A search finds every archived task whose text matches."
    rationale = "The archive is the bot's long-term record of what was done. An archive that dropped or let anyone rewrite anything would not be worth searching."
    category = "consistency"
    scope = [ref.component("engine"), ref.component("store")]
}

ael.Invariant("every_capture_is_filed") {
    title = "Every capture is filed"
    statement = "A capture is in its bot's set of unfiled captures from the commit that stores it until the bot files it as a note on a task, a subtask or a new task, whether or not the inbox item that carried it was delivered. A capture still unfiled after the bot went idle is an attention item in the decision queue."
    rationale = "A thought the user handed off and that silently went nowhere is worse than one they never sent."
    category = "liveness"
    scope = [ref.component("engine")]
}

# ---- State ------------------------------------------------------------------

ael.State(ref.component("engine"), "bot") {
    title = "Bot stream"
    statement = "Each bot is its own event stream with its own single writer. It owns the bot's tasks and its unfiled captures: their creation, cancellation, filing and reported outcome are decided here and nowhere else."
    form = "model"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    derived_from = ref.component("store").state("event_log")
    preserves = [ref.invariant("single_writer_per_stream")]
}

ael.State(ref.component("engine"), "task") {
    title = "Task lifecycle"
    statement = "One piece of work handed to a bot: a title, a brief (what to do and how to tell it is done), an optional project, where it came from, the bot that owns it, an optional parent task, a journal of status reports, its artifacts and its outcome. A project is any directory, and need not be a repository. Its phase is decided on the bot's stream. A task handed off starts queued; a subtask, or a task a bot made when it filed a capture, starts working, since the bot has already taken it. Its subtasks, worker threads, count of open decisions and whether it needs the user are a read model folded from the log across streams, never written by a command."
    form = "model"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    derived_from = ref.component("store").state("event_log")
    phases = ["queued", "working", "done", "failed", "cancelled", "archived"]
    transitions = [
        ael.Transition {
            from = "queued"
            to = "working"
            via = [ref.component("engine").operation("deliver_to_thread")]
            condition = "The bot's harness accepted the turn that carries the task."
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
            via = [ref.component("engine").operation("submit_task"), ref.component("engine").operation("report_task")]
            condition = "The user cancelled it, or its parent was cancelled or failed."
        }
        ael.Transition {
            from = "working"
            to = "cancelled"
            via = [ref.component("engine").operation("submit_task"), ref.component("engine").operation("report_task")]
            condition = "The user cancelled it, or its parent was cancelled or failed. Interrupting its workers and withdrawing its open decisions are pending effects."
        }
        ael.Transition {
            from = "done"
            to = "archived"
            via = [ref.component("engine").operation("archive_task")]
            condition = "The archive delay passed, or the user archived it. A subtask is archived with its parent."
        }
        ael.Transition {
            from = "failed"
            to = "archived"
            via = [ref.component("engine").operation("archive_task")]
            condition = "The archive delay passed, or the user archived it."
        }
        ael.Transition {
            from = "cancelled"
            to = "archived"
            via = [ref.component("engine").operation("archive_task")]
            condition = "The archive delay passed, or the user archived it."
        }
        ael.Transition {
            from = "archived"
            to = "done"
            via = [ref.component("engine").operation("archive_task")]
            condition = "The user unarchived a task that had finished done."
        }
        ael.Transition {
            from = "archived"
            to = "failed"
            via = [ref.component("engine").operation("archive_task")]
            condition = "The user unarchived a task that had failed."
        }
        ael.Transition {
            from = "archived"
            to = "cancelled"
            via = [ref.component("engine").operation("archive_task")]
            condition = "The user unarchived a task that had been cancelled."
        }
    ]
    preserves = [
        ref.invariant("work_is_traceable_to_a_task")
        ref.invariant("single_writer_per_stream")
        ref.invariant("parent_finishes_after_subtasks")
        ref.invariant("archive_keeps_everything")
    ]
}

ael.State(ref.component("engine"), "artifact") {
    title = "Task artifact"
    statement = "A typed record on a task of something its work produced or used: a file (a link to the file where it lives on disk, never a copy: its last known path, the operating system's file ID, a botd tag in its extended attributes and a fingerprint of its size and content hash, so the link follows the file when it is moved or renamed, and is shown as unsure or lost rather than guessed when no layer finds it), a pull or merge request (forge, URL and number), a branch, a commit, or a link. Each has a title and who attached it. A pull request's state is refreshed only from a forge the user configured."
    form = "model"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    derived_from = ref.component("store").state("event_log")
    preserves = [ref.invariant("archive_keeps_everything")]
}

ael.State(ref.component("store"), "task_index") {
    title = "Task search index"
    statement = "A full-text index over every task, active or archived: its title, brief, journal, outcome, artifact titles, the text of its Markdown and text file artifacts as the log recorded it when each was linked or seen to change, and the messages of its threads. It is updated in the same transaction as the events that change it, and rebuilt from the log, never from project files, when it is missing or its version changes."
    form = "store"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    derived_from = ref.component("store").state("event_log")
    consistency = "A task is searchable once the commit that changed it is visible to readers."
    preserves = [ref.invariant("read_models_are_rebuildable"), ref.invariant("archive_keeps_everything")]
}

ael.State(ref.component("engine"), "inbox") {
    title = "Thread inbox"
    statement = "For each thread, the ordered items waiting to be given to its agent: a new task, a capture to file, a decision answer, a worker's result, a scheduled wake, a restart notice or a message from another agent. An item is delivered when the turn that carries it reached running and the harness did not drop the prompt. Until then it is pending."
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
            via = [ref.component("engine").operation("ingest_harness_event")]
            condition = "The harness confirmed the turn started, or echoed the steer."
        }
        ael.Transition {
            from = "in_turn"
            to = "pending"
            via = [ref.component("engine").operation("ingest_harness_event"), ref.component("engine").operation("recover")]
            condition = "The turn ended before the harness accepted the prompt, the harness dropped it, or the server restarted first."
        }
    ]
    preserves = [ref.invariant("effects_survive_crashes"), ref.invariant("handoff_is_durable_before_acknowledged")]
}

ael.State(ref.component("engine"), "decision") {
    title = "Decision lifecycle"
    statement = "One thing waiting on the user: its kind, who raised it, for which task and thread, the question, the options, and whether it lives only as long as a harness session or is durable. Each item is decided on the stream of the thread that raised it. The queue is the read model of all open items."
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
                ref.component("engine").operation("ingest_harness_event")
                ref.component("engine").operation("report_task")
                ref.component("engine").operation("submit_task")
            ]
            condition = "The agent that raised it no longer needs it, the condition behind an attention item cleared, or its task finished or was cancelled."
        }
        ael.Transition {
            from = "open"
            to = "expired"
            via = [ref.component("engine").operation("ingest_harness_event"), ref.component("engine").operation("recover")]
            condition = "A harness request whose session ended before it was answered. The owning agent is told on its next turn."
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

ael.Operation(ref.component("engine"), "capture") {
    title = "Capture a thought"
    statement = "Commits a loose thought from the user, with an optional project and origin, to a bot's inbox on the bot's stream, for the bot to file."
    calls = [ref.component("store").operation("commit"), ref.component("engine").operation("deliver_to_thread")]
    writes = [ref.component("engine").state("bot"), ref.component("engine").state("inbox")]
    pre = ["The command carries a unique command id, so a retried capture is stored once."]
    post = ["The capture and its inbox item are durable, in one commit, before the caller is answered."]
    errors = {
        NoSuchBot = "The named bot is not configured. Nothing is stored and the reply lists the configured names."
        NoDefaultBot = "None was named and no default is configured. Nothing is stored."
        ProjectNotFound = "The project name is unknown, or the path does not exist on the server. Nothing is stored and the reply lists known projects."
    }
    preserves = [ref.invariant("handoff_is_durable_before_acknowledged"), ref.invariant("commands_are_idempotent"), ref.invariant("every_capture_is_filed")]
    satisfies = [ref.requirement("capture_from_anywhere")]
}

ael.Operation(ref.component("engine"), "file_capture") {
    title = "File a capture"
    statement = "Records where a bot filed a capture, through the agent tool endpoint: as a note in an existing task's journal, as a new subtask of a task, or as a new task. Creating the task or subtask happens in the same commit."
    interface = ref.interface("agent_tools")
    calls = [ref.component("store").operation("commit")]
    writes = [ref.component("engine").state("task"), ref.component("engine").state("bot")]
    pre = ["The caller is the standing thread of the bot that owns the capture."]
    post = ["The capture names the task it went to, and leaves the bot's unfiled captures."]
    errors = {
        AlreadyFiled = "The capture was filed before. The reply names where it went."
        NoSuchTask = "The task is not one of this bot's, or it is archived."
    }
    preserves = [ref.invariant("every_capture_is_filed"), ref.invariant("work_is_traceable_to_a_task")]
    satisfies = [ref.requirement("capture_from_anywhere")]
}

ael.Operation(ref.component("engine"), "create_subtask") {
    title = "Create a subtask"
    statement = "Creates a task under an open task of the same bot, with its own title and brief, through the agent tool endpoint."
    interface = ref.interface("agent_tools")
    calls = [ref.component("store").operation("commit")]
    writes = [ref.component("engine").state("task"), ref.component("engine").state("bot")]
    pre = ["The caller is the standing thread of the bot that owns the parent."]
    post = ["The subtask starts working at once: it is part of work the bot already took."]
    errors = {
        NoSuchTask = "The parent is not one of this bot's tasks."
        TaskFinished = "The parent is done, failed, cancelled or archived."
    }
    preserves = [ref.invariant("parent_finishes_after_subtasks"), ref.invariant("work_is_traceable_to_a_task")]
    satisfies = [ref.requirement("tasks_hold_their_work")]
}

ael.Operation(ref.component("engine"), "order_task") {
    title = "Order a task after another"
    statement = "Adds or removes a link that makes a task start after, or finish after, another task of the same bot, for the bot's standing thread through the agent tool endpoint or for the user through the wire protocol. A link can also be given when a task or subtask is made."
    interface = ref.interface("agent_tools")
    calls = [ref.component("store").operation("commit")]
    writes = [ref.component("engine").state("task"), ref.component("engine").state("bot")]
    pre = ["The task is open, and the task it names is the same bot's and is not failed or cancelled."]
    post = [
        "The task's summary lists what it comes after and what it still waits on."
        "Adding a link that exists, or removing one that does not, records nothing."
        "When a task is done, its bot's standing thread is told each task that no longer waits."
    ]
    errors = {
        NoSuchTask = "A task is not one of this bot's tasks."
        TaskFinished = "The task to order is done, failed, cancelled or archived."
        OrderLoop = "The link would make a loop, or join a task to its own ancestor or subtask."
        TooManyLinks = "The task already comes after 16 tasks."
    }
    preserves = [ref.invariant("tasks_finish_in_order"), ref.invariant("single_writer_per_stream")]
    satisfies = [ref.requirement("tasks_wait_on_each_other")]
}

ael.Operation(ref.component("engine"), "attach_artifact") {
    title = "Attach or remove an artifact"
    statement = "Adds an artifact to a task, or removes one, for an agent through the agent tool endpoint or for the user through the wire protocol."
    interface = ref.interface("agent_tools")
    calls = [ref.component("store").operation("commit")]
    writes = [ref.component("engine").state("artifact")]
    pre = ["An agent may attach only to tasks it serves: a worker to its own task, a standing thread to any of its bot's open tasks."]
    post = ["A removed artifact stays in the log and the task's history shows who removed it."]
    errors = {
        NoSuchTask = "The task does not exist or the caller does not serve it."
        TaskArchived = "The task is archived and read-only."
    }
    preserves = [ref.invariant("archive_keeps_everything")]
    satisfies = [ref.requirement("tasks_hold_their_work")]
}

ael.Operation(ref.component("engine"), "archive_task") {
    title = "Archive or unarchive a task"
    statement = "Moves a finished top-level task and all its subtasks to the archive, when the archive delay passes or the user asks, or brings it back."
    calls = [ref.component("store").operation("commit")]
    writes = [ref.component("engine").state("task")]
    pre = ["The task is done, failed or cancelled, and is not a subtask: subtasks go with their parent."]
    post = ["Unarchiving returns the task and its subtasks to the phases they finished in."]
    errors = {
        TaskNotFinished = "The task is still queued or working."
    }
    preserves = [ref.invariant("archive_keeps_everything")]
    satisfies = [ref.requirement("finished_work_stays_searchable")]
}

ael.Operation(ref.component("engine"), "search_tasks") {
    title = "Search and read tasks"
    statement = "Answers a full-text query over tasks, active and archived, with the matching tasks ranked and a short excerpt each, and reads one task whole. Agents call it as the `search_tasks` and `read_task` tools; front ends call it through the wire protocol."
    interface = ref.interface("agent_tools")
    calls = [ref.component("store").operation("read")]
    reads = [ref.component("engine").state("task"), ref.component("engine").state("artifact")]
    post = ["An agent finds only the tasks of its own bot. An operator finds every task."]
    preserves = [ref.invariant("archive_keeps_everything")]
    satisfies = [ref.requirement("finished_work_stays_searchable")]
}

ael.Operation(ref.component("engine"), "deliver_to_thread") {
    title = "Deliver into a thread's inbox"
    statement = "Gives a thread's agent its next pending inbox item, as a new turn when the thread is idle or as a steer when it is running and the harness supports steering. It serves any thread: a bot's standing thread, or a worker that raised a decision or was sent a message."
    calls = [ref.component("engine").operation("dispatch")]
    writes = [ref.component("engine").state("inbox"), ref.component("engine").state("task")]
    post = [
        "Items are given in the order they were committed."
        "Delivery is at least once into the harness and exactly once in the log: the turn that carries an item has a command id derived from the item, so a retry after a crash cannot commit it twice, but a harness that received the prompt just before a crash may see it again and is told so."
        "An item that cannot be steered into a running turn waits and starts the next turn."
        "If the thread's harness session is gone, a new one is opened and the thread resumes."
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
    statement = "Records the user's answer to a queued item on the stream of the thread that raised it. Passing the answer on is a pending effect: a harness request is answered on its live session, and a durable decision's answer becomes an inbox item for the thread that raised it, whether that is a bot or a worker."
    calls = [
        ref.component("store").operation("commit")
        ref.component("harness_api").operation("drive_session")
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
        "The worker's permission mode is never higher than its caller's, whatever the preset says. A preset that names no mode or model takes `[threads] permission_mode` and `default_model`, cut to the caller's mode."
        "A worker started from a preset holds the steps in the preset's `ask_before`, and a worker a preset worker starts with no preset holds the steps its parent does. A preset that runs on another profile or model than the caller's waits for the user's yes, and the approval shows the mode, the tools, the profile and model, the held steps and the instructions, and is refused if the preset reads otherwise when it is approved."
        "In a Git repository a worker gets its own worktree unless the caller asks to share one, so reverting one worker cannot undo another's edits. Elsewhere workers share the project directory."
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
    post = [
        "A status line is added to the task's journal."
        "Withdrawing a finished task's open decisions is a pending effect, so a task can finish while decisions are open."
    ]
    errors = {
        OpenSubtasks = "The task cannot be reported done while a subtask is queued or working. The reply lists them."
    }
    preserves = [ref.invariant("work_is_traceable_to_a_task"), ref.invariant("decision_queue_is_complete"), ref.invariant("parent_finishes_after_subtasks")]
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

ael.Operation(ref.component("cli"), "capture") {
    title = "bot capture"
    statement = "Connects to the default or named host, hands a thought from the arguments or standard input to the named bot or the default one, and exits. It prints the capture's id. `--project` names a project when the thought belongs to one."
    interface = ref.interface("wire_protocol")
    effects = ["io"]
    post = [
        "It exits with success only after the server acknowledged the capture."
        "It starts a local server when none is running and auto-start is enabled."
        "It never opens the full-screen interface."
    ]
    errors = {
        Unreachable = "No route to the host worked. Nothing was sent and the exit status is a failure."
        OutcomeUnknown = "The connection dropped after sending. Running the command again with the printed command id cannot store a second capture."
    }
    preserves = [ref.invariant("handoff_is_durable_before_acknowledged"), ref.invariant("clients_see_only_the_wire")]
    satisfies = [ref.requirement("capture_from_anywhere")]
}

ael.Operation(ref.component("cli"), "tasks") {
    title = "bot tasks and bot task"
    statement = "Lists a bot's tasks as a tree, searches tasks with `bot tasks search <query>` (`--archived` to include the archive), shows one task with its subtasks, journal, artifacts and threads, attaches an artifact with `bot task attach`, and archives or unarchives a task."
    interface = ref.interface("wire_protocol")
    effects = ["io"]
    post = ["`--json` prints machine-readable output for scripts and terminal pickers."]
    preserves = [ref.invariant("clients_see_only_the_wire")]
    satisfies = [ref.requirement("tasks_hold_their_work"), ref.requirement("finished_work_stays_searchable")]
}

ael.Operation(ref.component("cli"), "decide") {
    title = "bot decide"
    statement = "Lists the decision queue, and answers one item by id with a choice or free text, from the command line."
    interface = ref.interface("wire_protocol")
    effects = ["io"]
    post = ["It refuses to answer when it runs inside a harness session, because the server sees that peer as an agent."]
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
        "Run by an agent, it needs a first prompt and the bot's `sessions` to be `start` or `manage`, and prints that the session waits when `start_session` is in `ask_before`."
    ]
    errors = {
        Unreachable = "No route to the host worked. Nothing was started and the exit status is a failure."
    }
    preserves = [ref.invariant("clients_see_only_the_wire"), ref.invariant("commands_are_idempotent")]
    satisfies = [ref.requirement("ordinary_threads_stay_first_class")]
}

ael.Config(ref.component("engine"), "archive_after") {
    title = "tasks.archive_after"
    statement = "How long a finished task stays in the active views before it is archived, as a duration such as `7d`. `never` keeps finished tasks until the user archives them."
    set_at = "dynamic"
    default = "7d"
}

ael.Config(ref.component("memory"), "server") {
    title = "memory.server"
    statement = "Where the memory server is: `botmemd` (its socket), a Unix socket path, or an HTTP URL. `off` disables memory. Bot tokens for a server reached over TCP are not config: `bot memory login <bot>` stores them in `$XDG_DATA_HOME/botd/client/memory-tokens.toml`, an owner-only file."
    set_at = "boot"
    default = "botmemd"
}

ael.Operation(ref.component("botmemd"), "prime") {
    title = "Prime"
    statement = "Answers a Priming request for a bot's mind. Standing holds pinned memories, then traits, oldest first. Cued holds memories whose text matches the event, ranked by full-text score times a weight from how often a priming's reply cited the memory and how recently, and memories about the people named. Recent holds the bot's episodes of the last 14 days and intents due within 7 days or overdue. Each layer is filled whole items first, within its budget, and the rest counted as left out."
    effects = ["io"]
    post = [
        "botmemd serves one person, so every channel's only reader is that person and every memory of the bot's mind and the person's mind may be shown."
        "Every weight and window is a setting in the `[botmemd]` table, and the docs state the formula."
        "Each priming's decision id and items are appended to the priming log before the answer is sent."
    ]
    preserves = [ref.invariant("memory_files_are_the_record")]
    satisfies = [ref.requirement("bots_remember")]
}

ael.Operation(ref.component("botmemd"), "remember") {
    title = "Remember"
    statement = "Stores a memory as a new file in the bot's mind: `content` is the body, and `kind`, `channel_id`, `subject_ids`, `valid_to` and `payload` go in the front matter. A turn's `payload.prime` names the priming's decision id, and its `payload.cited` refs are resolved against that priming's logged items and counted as citations."
    effects = ["io", "blocking"]
    post = ["The file is written atomically and indexed before the call returns."]
    preserves = [ref.invariant("memory_files_are_the_record")]
    satisfies = [ref.requirement("bots_remember")]
}

ael.Operation(ref.component("botmemd"), "curate") {
    title = "Curate"
    statement = "Lists, reads, edits, pins, unpins and forgets memories, and exports or imports a mind as a folder of Markdown files. Forgetting moves the file to `forgotten/` in the mind's folder, where the user can restore or delete it."
    effects = ["io", "blocking"]
    preserves = [ref.invariant("memory_files_are_the_record")]
    satisfies = [ref.requirement("see_and_fix_memory")]
}

ael.Operation(ref.component("engine"), "curate_memory") {
    title = "Curate a bot's memory"
    statement = "Passes a curation request from an operator to the configured memory server as the named bot's agent, and returns its answer. Reads are open to observers; changes only to operators, never to a harness agent's peer."
    interface = ref.interface("wire_protocol")
    effects = ["io"]
    errors = {
        Unsupported = "The memory server does not offer that call, by its capabilities."
        MemoryUnavailable = "No memory server is configured, or it cannot be reached."
    }
    preserves = [ref.invariant("botd_knows_memory_only_by_protocol"), ref.invariant("requests_are_never_auto_answered")]
    satisfies = [ref.requirement("see_and_fix_memory")]
}

ael.Operation(ref.component("botmemd"), "service") {
    title = "botmemd service and status"
    statement = "`botmemd service install` and `uninstall` register botmemd with launchd or as a systemd user unit, as `botd service install` does for botd, which also installs botmemd's unit unless `memory.server` names another server. `botd status` shows each service, whether it runs, its socket and its data directory. Turning botmemd off is uninstalling its service and setting `memory.server`."
    effects = ["io"]
    satisfies = [ref.requirement("memory_works_out_of_the_box")]
}

ael.Operation(ref.component("cli"), "memory") {
    title = "bot memory"
    statement = "Lists, searches, shows, edits (in `$EDITOR`), pins, forgets, exports and imports a bot's memories through the server's `curate_memory`. A call the memory server does not support is reported, not faked."
    interface = ref.interface("wire_protocol")
    effects = ["io"]
    preserves = [ref.invariant("clients_see_only_the_wire"), ref.invariant("botd_knows_memory_only_by_protocol")]
    satisfies = [ref.requirement("see_and_fix_memory")]
}

ael.Operation(ref.component("cli"), "memory_check") {
    title = "bot memory check"
    statement = "Checks a memory server, the one `memory.server` names or a socket or loopback URL given, against the memory protocol and the promises of Priming a client can see from outside. It sends every call the server lists with good and bad input, and reports each rule as passed, failed or skipped, exiting nonzero when one fails. It acts only as the agent `botd-check`, and forgets what it wrote when the server offers `forget`."
    interface = ref.interface("memory_protocol")
    effects = ["io"]
    preserves = [ref.invariant("botd_knows_memory_only_by_protocol")]
    satisfies = [ref.requirement("see_and_fix_memory")]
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

ael.Decision("bots_are_harness_agents") {
    title = "A bot is a harness agent with botd's tools"
    statement = "A bot is a configured preset (profile, model, permission mode, instructions, home directory) running as an ordinary harness thread. What makes it a bot is its stream, its standing thread and its task tools. Every agent thread gets tools to start and message worker threads and to raise decisions. Only a standing thread can report task status and schedule its own wake-ups."
    description = "A bot's long-term memory lives in the memory server and reaches each turn as a priming. Its standing thread, kept usable by the harness's compaction, holds the current conversation, and its home directory holds files it writes."
    rationale = "The user's subscriptions are reached only through the harnesses. Reusing a normal thread means chat, steering, resume, compaction and approvals all work for bots with no second implementation."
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
    rationale = "A priming reaches the model every turn without the model deciding to look, and the memory server, not botd, decides what each reader may see. botmemd implements it, and Priming is specified in botd's own docs so the whole memory contract lives beside the bots that use it."
    rejected_alternatives = {
        memory_as_a_tool_only = "The model must decide to look and guess what to look for, and often answers as if it knew nothing."
        memory_file_in_the_home_directory = "Grows with every memory, cannot tell who will read a reply, and puts everything into every prompt."
        memory_store_inside_botd = "Would tie every bot to one implementation. botd ships botmemd instead, as a separate server behind the same protocol."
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

ael.Decision("tasks_form_a_tree") {
    title = "Tasks form a tree with a brief and artifacts"
    statement = "A task has a brief that describes the work on its own, can have subtasks under it, and carries typed artifacts. Threads belong to the most specific task they serve. Finished trees are archived together, never deleted, and indexed for full-text search."
    rationale = "The user wants tasks to be the backbone of the protocol: self-describing, nested, holding the work they produced, and still there to research when they are done."
    rejected_alternatives = {
        flat_tasks_with_tags = "Cannot say that one piece of work is part of another, or wait for the parts before the whole."
        artifacts_as_free_text_in_the_outcome = "A front end could not list, open or refresh them, and a pull request's state would be frozen at the moment it was written."
        delete_finished_tasks = "Loses the context that lets a coordinator answer what was done and why."
        search_through_the_memory_server_only = "Memory holds what a bot chose to remember. The archive holds what happened, and must not depend on which memory server is configured."
    }
    motivated_by = [ref.requirement("tasks_hold_their_work"), ref.requirement("finished_work_stays_searchable")]
    governs = [ref.component("engine"), ref.component("domain"), ref.component("store")]
}

ael.Decision("files_stay_where_they_are") {
    title = "Task files stay where they are, linked by more than a path"
    statement = "A file a task made, changed or was handed stays a plain file on the user's disk. The task links to it by its last path, the operating system's file ID, a botd tag in its extended attributes and a content fingerprint. While a task is open the daemon watches its files' folders for renames; otherwise it looks the file up by path, file ID, Git's renames and a search of bounded roots, in that order, and accepts only a strong match."
    rationale = "The user wants bots to work with the file system as it is, not a store of copies that recreates artifacts, and a path alone breaks when the user moves a file. Each layer survives something the others do not."
    rejected_alternatives = {
        copies_by_content_hash = "Recreates an artifact store beside the user's files, and the copy goes stale as soon as the user keeps working on the real file."
        path_only = "Breaks the first time the user tidies a folder."
        os_file_id_only = "Lost on a move to another disk and on editors' save-by-rename, and Linux cannot reopen a file by its ID without a privilege."
        whole_disk_search = "Slow, reads far beyond what the user handed to botd, and is hidden background work."
    }
    motivated_by = [ref.requirement("tasks_hold_their_work"), ref.requirement("finished_work_stays_searchable")]
    governs = [ref.component("engine"), ref.component("store")]
}

ael.Decision("captures_are_filed_by_the_bot") {
    title = "The bot files captures"
    statement = "A capture is an inbox item, not a task. The bot that receives it decides whether it is a note on a task, a subtask or a new task, and records that with a tool."
    rationale = "The user wants to hand off a thought without choosing where it goes. Making every capture a task would fill the task list with fragments that belong to work already under way."
    rejected_alternatives = {
        every_capture_is_a_task = "Splits one piece of work into many tasks the user then has to merge."
        user_picks_the_task = "Makes the user stop and decide, which is what capture exists to avoid."
    }
    motivated_by = [ref.requirement("capture_from_anywhere")]
    governs = [ref.component("engine"), ref.interface("agent_tools")]
}

ael.Decision("decisions_are_asynchronous_and_durable") {
    title = "Bot decisions are asynchronous and durable"
    statement = "An agent raises a decision with a tool call that returns at once. The answer arrives later as a message in its thread. Harness-native approvals and questions also enter the queue but stay bound to their live session."
    rationale = "The user answers on their own schedule, possibly after a restart. A bot that is not blocked can keep working on other tasks while one waits."
    rejected_alternatives = {
        block_the_tool_call_until_answered = "Holds a turn open for hours, dies with the harness process or a server restart, and stops the bot doing anything else."
        native_question_tools_only = "Harness questions exist only while their session lives, and differ per harness."
        per_thread_requests_without_a_queue = "The user would have to visit every thread to find what is blocked."
    }
    motivated_by = [ref.requirement("central_decision_queue"), ref.invariant("durable_decisions_outlive_processes")]
    governs = [ref.component("engine"), ref.interface("agent_tools")]
}

# ---------------------------------------------------------------------------
# Routines, webhooks and scripts.
# Work that is the same every time runs as a script, with no model. A
# routine wakes a bot only when its script says there is something to
# think about.
# ---------------------------------------------------------------------------

ael.Requirement("scripts_save_tokens") {
    title = "Scripts do the repeated work"
    statement = "A script is an executable file, in any language, whose header names it, says what it does and lists its arguments. Every bot can call the scripts it may see as tools, the user can run them with `bot script run`, and routines can run them. A script runs with no model. A bot that notices repeated work can propose a new script, which runs only once the user approved its text."
    rationale = "Tokens are for thinking. Work that is the same every time is cheaper, faster and easier to check as a script, in the way Swamp turns agent work into saved automation."
}

ael.Requirement("routines_and_webhooks") {
    title = "Routines and webhooks"
    statement = "A routine pairs a trigger (a schedule, a webhook or a botd event such as a task finishing) with an action (a script, a prompt to a bot, or a script whose result decides whether to prompt the bot). Webhooks are received on a listener the user turns on, each at its own path with its own secret."
    rationale = "The user wants work to start on a clock or when something happens elsewhere, without paying for a model to check whether there is anything to do."
}

ael.Invariant("scripts_run_only_when_trusted") {
    title = "A script runs only when the user trusts its text"
    statement = "A script in the user's own `$XDG_CONFIG_HOME/botd/scripts/` is trusted as the user's. A project's scripts are the `scripts` entries of its `.botd.toml`, and run only under `project_commands_need_approval`. A script a bot proposed is written to the user's folder only after the user approved its exact text from the decision queue. An agent's `run_script` call runs at once only when its thread's permission mode lets the agent run shell commands without asking; in any other mode each call is an approval in the decision queue. An agent may run a script only in the projects its token covers."
    rationale = "A script runs as the user. A bot or a cloned repository that could add one and run it unseen could do anything the user can."
    category = "security"
    scope = [ref.component("engine")]
}

ael.Invariant("webhooks_are_authenticated") {
    title = "Webhooks are authenticated and treated as data"
    statement = "The webhook listener is off until the user configures it. A delivery is accepted only on a configured path and only when its signature, made with that hook's secret, checks out. Its body reaches a routine's script as input and a bot's prompt only as quoted data, never as an instruction."
    rationale = "A listener reachable from outside is a way in. An unsigned or unknown delivery must not start work, and a payload written by a stranger must not steer a bot."
    category = "security"
    scope = [ref.component("server"), ref.component("engine")]
}

ael.Invariant("every_run_is_recorded") {
    title = "Every run is recorded"
    statement = "Each script run and each routine firing is an event with what started it, its arguments, its exit status and its bounded output. A run an agent started is on its thread's stream and attached to the task it serves; a run the user started is on the project's stream; a routine's firings and runs are on the routine's own stream. A run that was in flight when the server stopped is recorded as interrupted and is not started again on its own: committing a run's start completes the pending effect that asked for it."
    rationale = "Automation the user cannot audit is a hidden backing process, which the user rejects. A script is not known to be safe to repeat."
    category = "consistency"
    scope = [ref.component("engine")]
}

ael.State(ref.component("engine"), "routine") {
    title = "Routines and scripts"
    statement = "The routines read from `$XDG_CONFIG_HOME/botd/routines/*.toml`, one file each with a stable id, its trigger and its action, and the scripts found in the user's folder and in projects' `.botd.toml`, with their headers and approval. Each routine is its own event stream. Its runs are folded from the log. A routine is a file the user owns; a scheduled task is data an agent or user creates at run time. Both fire through `run_schedule`."
    form = "model"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    derived_from = ref.component("store").state("event_log")
    preserves = [ref.invariant("every_run_is_recorded"), ref.invariant("scripts_run_only_when_trusted")]
}

ael.Operation(ref.component("engine"), "run_script") {
    title = "Run a script"
    statement = "Runs a script with arguments, in the project of the task it serves or a project the caller names (for an agent, only one its token covers), with a bounded time and output, and returns its exit status and output. Agents call it as the `run_script` tool, operators with `bot script run`, and routines directly. The script's environment has no botd tokens."
    interface = ref.interface("agent_tools")
    calls = [ref.component("store").operation("commit")]
    writes = [ref.component("engine").state("routine")]
    effects = ["io"]
    post = ["The run's start is committed before the script starts, and its end after it exits."]
    errors = {
        NotTrusted = "The script needs an approval it does not have. A pending approval is in the decision queue."
        NotAllowed = "The project is outside what the caller's token covers, or the user declined the run's approval."
        Timeout = "The script ran past its limit and was stopped. The partial output is recorded."
    }
    preserves = [ref.invariant("scripts_run_only_when_trusted"), ref.invariant("every_run_is_recorded")]
    satisfies = [ref.requirement("scripts_save_tokens")]
}

ael.Operation(ref.component("engine"), "propose_script") {
    title = "Propose a script"
    statement = "Records a script a bot wrote, with its header and full text and the repeated work it replaces, as an approval in the decision queue. Approving it leaves a pending effect that writes the approved text to `$XDG_CONFIG_HOME/botd/scripts/`. A bot's standing thread is told, when one of its tasks finishes, which steps its workers ran more than once, so it can propose a script for them."
    interface = ref.interface("agent_tools")
    calls = [ref.component("store").operation("commit"), ref.component("engine").operation("raise_decision")]
    writes = [ref.component("engine").state("routine"), ref.component("engine").state("decision")]
    post = ["Nothing is written to disk until the user approved the text shown, and only under the XDG config directory."]
    preserves = [ref.invariant("scripts_run_only_when_trusted"), ref.invariant("decision_queue_is_complete")]
    satisfies = [ref.requirement("scripts_save_tokens")]
}

ael.Operation(ref.component("engine"), "fire_routine") {
    title = "Fire a routine"
    statement = "Runs a routine's action when its trigger fires: on its schedule through `run_schedule`, on a webhook delivery, or on a botd event it names. With a script and a bot, the script runs first and the bot is prompted, with the script's output as data, only when the script exits 0 and writes something to standard output. Empty output means nothing to do; a failure is recorded and raised as an attention item."
    calls = [
        ref.component("engine").operation("run_script")
        ref.component("engine").operation("submit_task")
        ref.component("store").operation("commit")
    ]
    writes = [ref.component("engine").state("routine")]
    pre = ["Each firing carries a command id derived from the routine and the trigger's fire time, the SHA-256 of the webhook's signed body, or the event's sequence, so a repeated or replayed trigger fires once."]
    post = [
        "A routine whose last run is still in flight records the new trigger as skipped instead of starting a second run."
        "A firing caused by an event on another stream is a pending effect, completed by committing the firing. Prompting the bot after the script is its own pending effect."
        "A routine prompts a bot only when its file sets `uses_model = true`, which the user writes or approves. Without it the script still runs, and a firing that would have prompted the bot is recorded as skipped for that reason. A routine with only a script needs no opt-in."
    ]
    preserves = [ref.invariant("commands_are_idempotent"), ref.invariant("every_run_is_recorded"), ref.invariant("webhooks_are_authenticated")]
    satisfies = [ref.requirement("routines_and_webhooks"), ref.requirement("scripts_save_tokens")]
}

ael.Operation(ref.component("server"), "serve_webhooks") {
    title = "Serve webhooks"
    statement = "Listens on the configured webhook address, with TLS unless the address is loopback (for a tunnel the user runs), checks each delivery's path and signature, and hands an accepted delivery to its routine."
    calls = [ref.component("engine").operation("fire_routine")]
    effects = ["io"]
    post = [
        "An unknown path or a bad signature is refused with no detail and starts nothing."
        "A delivery is acknowledged once its firing is committed."
    ]
    preserves = [ref.invariant("webhooks_are_authenticated")]
    satisfies = [ref.requirement("routines_and_webhooks")]
}

ael.Config(ref.component("server"), "webhooks") {
    title = "webhooks.listen and webhooks.hooks"
    statement = "The address the webhook listener binds, unset by default so no listener runs, and for each hook its path, the routine it fires, and `secret`, a key marked secret that holds the path of an owner-only file or the name of an environment variable."
    set_at = "boot"
}

ael.Operation(ref.component("cli"), "script") {
    title = "bot script and bot routines"
    statement = "`bot script list` shows every script a bot or the user can run with its trust, `bot script run <name> [args]` runs one, `bot routines` lists routines with their triggers and last runs, and `bot routines run <name>` fires one by hand. Running and firing are operator requests: a harness agent's peer on the socket is refused and must use `run_script`, with its mode check."
    interface = ref.interface("wire_protocol")
    effects = ["io"]
    preserves = [ref.invariant("clients_see_only_the_wire")]
    satisfies = [ref.requirement("scripts_save_tokens"), ref.requirement("routines_and_webhooks")]
}

ael.Decision("scripts_before_tokens") {
    title = "Scripts before tokens"
    statement = "Capabilities are plain executables with a header, found in folders the user can read. Routines run a script first and wake a model only when the script says so. Bots propose scripts for repeated work, and the user approves each text."
    rationale = "The user wants to stop spending tokens on work that is the same every time, and wants the automation to be open and obvious: files they can read, run by hand, and audit in the log."
    rejected_alternatives = {
        capabilities_as_typescript_modules = "Needs a JavaScript runtime, which botd does not ship, and hides simple commands behind a framework."
        every_routine_prompts_a_bot = "Spends tokens on every check, including the many where nothing changed."
        bots_run_scripts_they_wrote_unreviewed = "Lets an agent grant itself any power the user has."
    }
    motivated_by = [ref.requirement("scripts_save_tokens"), ref.requirement("routines_and_webhooks")]
    governs = [ref.component("engine"), ref.component("server"), ref.interface("agent_tools")]
}

# ---------------------------------------------------------------------------
# Bots working together.
# Bots form a tree read from their files. A bot reaches another bot only as
# its own file allows: a message, a hand-off, an escalation to its manager,
# or a new bot. Steps the user gates wait in the decision queue.
# ---------------------------------------------------------------------------

ael.Requirement("bots_work_together") {
    title = "Bots work together as a team"
    statement = "The user can arrange bots in a tree, each reporting to another bot or to the user, and let a bot message another bot, hand it a task, take a question up to the bot it reports to, open or manage sessions, and create bots, each only as far as its own file allows."
    rationale = "The user wants to organize bots the way a company is organized, with delegation down the tree, ad hoc talk where it is allowed, and escalation up it, while staying in charge of who can reach whom."
}

ael.Requirement("access_is_declared") {
    title = "What a bot may do is written in its file"
    statement = "Everything a bot may do beyond its own tasks is declared in the `[access]` table of its bot file: whom it reports to, whom it may message, hand tasks to and oversee, whether it may escalate, open or manage sessions and create bots, and which steps wait for the user's approval. A bot file with no `[access]` table reaches no other bot and opens no session."
    rationale = "The user wants every setting open and obvious where it lives. A permission that exists only in a running process or a database cannot be read, reviewed or versioned."
}

ael.Requirement("approval_gates") {
    title = "The user chooses which steps wait for them"
    statement = "A bot file, a profile and `[threads]` can each list steps that wait for the user's approval (`ask_before`): messaging a bot, handing off a task, starting a worker thread, opening a session, creating a bot, running a script, and sending anything off the machine. A gated step is an approval in the decision queue, and the agent that asked is told the outcome as an inbox item."
    rationale = "The user wants rules and approval gates for bots, threads and sessions, set in config rather than asked about case by case."
}

ael.Invariant("bot_reach_is_checked") {
    title = "A bot reaches another bot only as its file allows"
    statement = "Every message, hand-off, escalation, session action and bot creation an agent asks for is checked against the access of the bot it acts for, as the files say when the request is committed. A refused request changes nothing but its own refusal event, and the refusal names the key that would allow it. A worker thread reaches no bot at all: the bot-reaching tools are its bot's standing thread's alone. A bot may always answer a message it received, whatever its `talk_to` says. Nothing in a bot file limits the daemon's owners, who can message any bot."
    rationale = "A permission checked anywhere but at the moment of the request could be stale, and an agent that can ask for anything must not be the one to decide what it may have."
    category = "security"
    scope = [ref.component("engine"), ref.interface("agent_tools")]
}

ael.Invariant("bot_tree_has_no_loops") {
    title = "The reporting tree has no loops"
    statement = "Following `reports_to` from any bot reaches a bot that reports to the user. A set of bot files that would make a loop, or a `reports_to` that names no configured bot, is a config error that names the bots involved, and those bots keep their persona and their place in the tree, and none of the reach their last file gave, until it is fixed."
    rationale = "Escalation climbs the tree and groups such as `team` walk down it. A loop would make both run forever."
    category = "consistency"
    scope = [ref.component("config"), ref.component("engine")]
}

ael.Invariant("bot_chains_are_bounded") {
    title = "Chains between bots are bounded"
    statement = "Every message, hand-off and escalation carries a step count: one when the turn that sent it was started by the user, a routine or a schedule, and one more than the item that started the turn otherwise. The count rides on the inbox item, the turn, the worker's result and the task, and is counted once, when the item enters the inbox, so a bot cannot reset it, and a call made outside a turn, or a result whose turn is gone, is refused or counts as the limit. A step whose count would pass `bots.max_hops` is refused and raised as an attention item. A task cannot be handed to a bot that an open task of the caller came through, nor back to the caller's own bot."
    rationale = "Two bots allowed to talk could otherwise answer each other forever and spend the user's tokens with nobody watching."
    category = "liveness"
    scope = [ref.component("engine")]
}

ael.Invariant("created_bots_never_exceed_their_maker") {
    title = "A bot never creates a bot with more access than its own"
    statement = "A bot file written by `create_bot` reports to its maker or to a bot below it, names only bots its maker may reach (never groups), has a permission mode no higher than its maker's, and allows no oversight, bot creation or step free of approval that its maker lacks, and no session at all. Its `create_bots` is never more than its maker's."
    rationale = "Without this rule, one bot allowed to create bots could grant itself, through a bot it made, any power the user withheld."
    category = "security"
    scope = [ref.component("engine")]
}

ael.Invariant("handed_off_work_returns") {
    title = "Handed-off work comes back"
    statement = "A task handed off from another task records the task it came from, and the task it came from lists it. When the handed-off task finishes, its outcome becomes an inbox item for the bot that handed it off. A task cannot be reported done while a task handed off from it is open."
    rationale = "Delegation the delegator never hears back from leaves work half done with nobody responsible for it."
    category = "consistency"
    scope = [ref.component("engine"), ref.component("domain")]
}

ael.Config(ref.component("engine"), "bot_access") {
    title = "The `[access]` table of a bot file"
    statement = "`reports_to` (a bot name, empty for the user), `talk_to` and `delegate_to` (lists of bot names, addresses of bots on linked daemons such as `support@acme`, and groups: `manager`, `reports`, `team`, `peers`, `all`), `escalate` (boolean), `oversee` (`none`, `reports` or `team`), `sessions` (`none`, `start` or `manage`), `create_bots` (`no`, `ask` or `yes`), `configure` (what the bot may change through `bot`: bot names and groups, `self`, and `routines`, `scripts` and `settings`), `people` (which members may use the bot on a shared daemon, see `bot_people`), and `ask_before` (a list of steps: `message_bot`, `hand_off_task`, `start_worker`, `start_session`, `create_bot`, `run_script`, `send`, `configure`). Groups are resolved from the bot files at each request. Defaults: no manager, no one to talk to, `delegate_to = []`, `escalate = true`, `oversee = \"none\"`, `sessions = \"none\"`, `create_bots = \"no\"`, `configure = []`, `ask_before = []`. Profiles and `[threads]` take `ask_before` too."
    set_at = "dynamic"
}

ael.Config(ref.component("engine"), "max_hops") {
    title = "bots.max_hops"
    statement = "The most bot-to-bot steps that may follow one action of the user, a routine or a schedule before botd stops the chain and asks the user."
    set_at = "dynamic"
    default = "6"
}

ael.Operation(ref.component("engine"), "list_bots") {
    title = "List the bots an agent may reach"
    statement = "Answers the `list_bots` tool with the bots the caller's bot may message, hand tasks to, escalate to or oversee, each with its description and which of those it may do, and with the caller's own name and manager."
    interface = ref.interface("agent_tools")
    calls = [ref.component("store").operation("read")]
    reads = [ref.component("engine").state("bot")]
    post = ["A bot the caller may not reach in any way is not listed."]
    preserves = [ref.invariant("bot_reach_is_checked")]
    satisfies = [ref.requirement("bots_work_together")]
}

ael.Operation(ref.component("engine"), "message_bot") {
    title = "Message another bot"
    statement = "Puts a message from one bot into another bot's standing thread inbox, through the `message_bot` tool, with an optional task it is about and, for an answer, the message it answers. The message, its sender and its hop count are committed on the receiving bot's stream."
    interface = ref.interface("agent_tools")
    calls = [ref.component("store").operation("commit"), ref.component("engine").operation("raise_decision")]
    writes = [ref.component("engine").state("inbox"), ref.component("engine").state("bot")]
    pre = ["The command carries a unique command id, so a retried message is stored once."]
    post = [
        "The message reaches the receiver only when the sender's `talk_to` allows it, it answers a message the sender received, or the receiver is the sender's manager or a bot it oversees and the message is about a task they share."
        "When `ask_before` gates it, the message waits as an approval in the decision queue and is delivered only once approved."
    ]
    errors = {
        NotAllowed = "The sender's access does not reach the receiver. The reply names the key that would allow it."
        NoSuchBot = "The named bot is not configured."
        TooManyHops = "The chain passed `bots.max_hops`. An attention item is raised."
    }
    preserves = [ref.invariant("bot_reach_is_checked"), ref.invariant("bot_chains_are_bounded"), ref.invariant("commands_are_idempotent")]
    satisfies = [ref.requirement("bots_work_together"), ref.requirement("approval_gates")]
}

ael.Operation(ref.component("engine"), "hand_off_task") {
    title = "Hand a task to another bot"
    statement = "Creates a task on another bot's stream, through the `hand_off_task` tool, with its own title and brief, recording the task it was handed off from when one is named. The receiving bot coordinates it like any task. Its outcome returns to the bot that handed it off."
    interface = ref.interface("agent_tools")
    calls = [ref.component("store").operation("commit"), ref.component("engine").operation("raise_decision")]
    writes = [ref.component("engine").state("task"), ref.component("engine").state("bot"), ref.component("engine").state("inbox")]
    pre = ["The receiver is in the caller's `delegate_to` and has a standing thread, and a task the hand-off is named under, when there is one, is an open task of the caller. The command carries a unique command id."]
    post = [
        "The hand-off is recorded on the caller's bot stream, and the task it is named under, when there is one, lists it, in one commit. The receiving bot then takes it as its own queued task through an effect under the effect's own id, so it is taken once. A receiver that is gone or refuses it ends the hand-off as failed, and the caller reads that as the outcome."
        "When `ask_before` gates it, nothing is recorded until the user approves, and it is then done exactly as the user read it."
    ]
    errors = {
        NotAllowed = "The caller's `delegate_to` does not include the receiver."
        NoSuchBot = "No bot the caller can reach has that name, or the bot has no standing thread yet."
        NoSuchTask = "The task to hand off from is not one the caller serves."
        WouldLoop = "The receiver already coordinates a task this one was handed off from."
        TooManyHops = "The chain passed `bots.max_hops`. An attention item is raised."
    }
    preserves = [ref.invariant("bot_reach_is_checked"), ref.invariant("bot_chains_are_bounded"), ref.invariant("handed_off_work_returns"), ref.invariant("work_is_traceable_to_a_task")]
    satisfies = [ref.requirement("bots_work_together"), ref.requirement("approval_gates")]
}

ael.Operation(ref.component("engine"), "escalate") {
    title = "Escalate to the bot above"
    statement = "Takes a question, a blocker or a result up the tree, through the `escalate` tool, as an inbox item for the bot the caller's bot reports to, tied to a task when one is named. The manager answers with `message_bot`, escalates further, or raises a decision. A bot that reports to the user escalates as a decision in the user's queue."
    interface = ref.interface("agent_tools")
    calls = [ref.component("store").operation("commit"), ref.component("engine").operation("raise_decision")]
    writes = [ref.component("engine").state("inbox"), ref.component("engine").state("bot")]
    post = [
        "The escalation names the task, the bot it came from and its hop count."
        "When `ask_before` holds `message_bot`, an escalation to a bot waits for the user's approval as a message does."
    ]
    errors = {
        NotAllowed = "The caller's bot has `escalate = false`."
        TooManyHops = "The chain passed `bots.max_hops`. An attention item is raised."
    }
    preserves = [ref.invariant("bot_reach_is_checked"), ref.invariant("bot_chains_are_bounded"), ref.invariant("decision_queue_is_complete")]
    satisfies = [ref.requirement("bots_work_together")]
}

ael.Operation(ref.component("engine"), "create_bot") {
    title = "Create a bot"
    statement = "Writes a new bot file under `$XDG_CONFIG_HOME/botd/bots/`, through the `create_bot` tool, from the name, description, instructions, model and access a bot proposes. With `create_bots = \"ask\"`, or `create_bot` in `ask_before`, the whole file waits in the decision queue and is written only once approved. Writing the file is a pending effect, and the new bot loads like any bot file."
    interface = ref.interface("agent_tools")
    calls = [ref.component("store").operation("commit"), ref.component("engine").operation("raise_decision")]
    writes = [ref.component("engine").state("bot"), ref.component("engine").state("decision")]
    effects = ["io"]
    post = [
        "The file is written only under the XDG config directory, whole or not at all, never over an existing file, and records in a comment which bot made it."
        "A new bot never takes the name or the identity of a bot that exists, was removed or has a file that does not load, nor of any bot whose id the name gives, nor a name that has a soul file. Only the file the user read when it waited for approval is written."
        "A bot cannot edit or remove a bot file. The user does that."
    ]
    errors = {
        NotAllowed = "The caller's `create_bots` is `no`, or the proposed access is more than the caller's own."
        NameTaken = "A bot, a removed bot, a file or a soul file already has the name, or the id the name gives."
    }
    preserves = [ref.invariant("created_bots_never_exceed_their_maker"), ref.invariant("bot_tree_has_no_loops"), ref.invariant("decision_queue_is_complete")]
    satisfies = [ref.requirement("bots_work_together"), ref.requirement("access_is_declared")]
}

ael.Operation(ref.component("engine"), "manage_sessions") {
    title = "Open, list, read, message and stop plain sessions for a bot"
    statement = "Lets a bot's agent open a plain session on a project for the user (`bot new`, the tool `start_session`, step `start_session`) and list plain sessions (`bot sessions`, the tool `list_sessions`), as its `sessions` key allows. Both reach the engine as one `agent_command` request of the wire protocol, which carries a tool's name and arguments and is answered through the same code and the same error type as a call on the tool endpoint. A session a bot opened shows which bot opened it, in its first message and in the record of its thread. It also reads (`read_session`, `bot session show`), messages (`message_session`, `bot session send`) and stops (`stop_session`, `bot session stop`) one plain session, each held by the step of its own name. A bot's standing thread, a worker thread and a thread of any other bot are never reached."
    interface = ref.interface("wire_protocol")
    calls = [ref.component("store").operation("commit"), ref.component("engine").operation("dispatch"), ref.component("engine").operation("raise_decision")]
    writes = [ref.component("engine").state("inbox")]
    post = [
        "`sessions = \"start\"` allows opening sessions. `\"manage\"` also allows listing the newest 100 plain sessions. `start_session` in `ask_before` never holds `list_sessions`."
        "A session a bot opens runs with a permission mode no higher than the bot's own, with no more tools, on the bot's profile and model, and with the bot's origin. A bot has at most three open sessions it opened, and a fourth is refused."
        "A bot's worker thread may not open, list, read, message or stop sessions."
        "`sessions = \"start\"` reaches the plain sessions the bot opened and `\"manage\"` any plain session. Under `start`, a session that is not the bot's own, one that does not exist and a thread that is not a plain session are refused in the same words, and the refusal names the key."
        "A message into a session is queued as the bot's, framed with the bot's name, with the bot's origin, once for the same text in the same turn, and is refused for an archived session."
        "Stopping a session interrupts its running turn, cancels its queued turns, drops its waiting messages and withdraws its open decisions, archives nothing, and answers that it stopped only when something ran, waited or was open."
        "A message into a session that runs in a wider permission mode than the bot's own thread, or with a kind of tool the thread lacks, waits for the person whatever `ask_before` says, with the session's mode and tools in the approval, and is refused on release if either changed."
        "A thread whose role is not a plain session, including one this botd does not know, is refused as no session. `read_session` shows a session with a message waiting as queued, and changes nothing."
        "`read_session` answers at most 12,000 characters of messages, newest kept."
        "Each session tool answers an object with a `result` of its own kind, and a held call answers `waiting` with the decision, as `start_session` does."
        "A held read, message or stop is done only when the person approves and the bot may still reach the same plain session, with the same title and project."
        "The project is resolved to an absolute folder that exists, with symbolic links followed and no `..` part, and a project, a title or a prompt with a control character is refused before anything waits, opens or is logged as an access refusal."
        "When `start_session` is in `ask_before`, the session opens only after the user approves the decision that shows the resolved project, the mode, the tools, the profile and model and the prompt whole, and it is refused if any of them has changed since."
    ]
    errors = {
        NotAllowed = "The caller's `sessions` does not cover the call, a worker asked, the session is not one the bot may reach, or the bot already has three open sessions."
        Invalid = "The call has a control character, an empty or too long text, or a project that is not an absolute folder without a `..` part."
        ProjectNotFound = "The project is not a folder that exists."
    }
    preserves = [ref.invariant("bot_reach_is_checked")]
    satisfies = [ref.requirement("bots_work_together")]
}

ael.Decision("access_lives_in_bot_files") {
    title = "Bot access lives in each bot's file, closed by default"
    statement = "Each bot's file declares its own manager and what it may reach. The tree and the groups are derived from all the files. The daemon checks every request against them when it is committed, and the user is above every bot."
    rationale = "The user wants each bot's powers explicit in its config. Putting them in the bot's own file keeps one file per bot, as everything else in botd is, and makes a bot's reach readable in one place."
    rejected_alternatives = {
        one_org_chart_file = "A second file that must agree with every bot file, and a bot's powers would be split across two places."
        receiver_side_allow_lists = "Two lists to change for every link, and a bot's own file would not say what it can do."
        open_by_default = "Adding one bot would let it reach every other, which the user must then think to forbid."
        access_granted_by_agents_at_run_time = "A permission held only in the log cannot be read in config, and an agent could talk another into granting more."
    }
    motivated_by = [ref.requirement("bots_work_together"), ref.requirement("access_is_declared")]
    governs = [ref.component("engine"), ref.component("config"), ref.interface("agent_tools")]
}

# ---------------------------------------------------------------------------
# Notifications.
# The daemon, not a front end, decides who to tell. It prefers the front
# end the user is using now, then the notifiers in [notify].
# ---------------------------------------------------------------------------

ael.Requirement("asks_find_the_user") {
    title = "What waits on the user reaches them"
    statement = "When something enters the decision queue, or another event the user asked to hear about happens, botd tells the user through a front end they are using now. When none is in use, or none is attached, it uses the notifiers configured in `[notify]`: the operating system's notifications, a script, or a webhook. Any front end can register over the wire protocol to receive notifications and offer answers."
    rationale = "The user sets approval gates so that they are asked, and an ask that only shows in a TUI nobody is looking at waits forever."
}

ael.Invariant("notifications_never_answer") {
    title = "A notifier can never answer"
    statement = "A notification carries the question, its choices and the decision's id, never a token. Only a paired device or an operator on the local socket can answer, through the wire protocol, whatever notifier delivered the ask. Every notification sent, and every notifier that failed, is written to botd's log files."
    rationale = "Notifiers include scripts and webhooks the user wires to other services. If a notification could answer, so could anyone who can read it."
    category = "security"
    scope = [ref.component("server"), ref.interface("wire_protocol")]
}

ael.Operation(ref.component("server"), "report_presence") {
    title = "A front end reports whether it is in use"
    statement = "A connection tells the server, through a wire request, whether its front end is in use (focused and used in the last `notify.idle_after`), in the background (open but not focused), or idle, and which bot, session or thread it shows. The TUI reports from terminal focus events and key and mouse input, and from Rex's tab state under Rex. A connection can also register as a notifier, naming the events it takes."
    interface = ref.interface("wire_protocol")
    post = ["Presence is held in memory per connection and dropped when the connection closes. It is never stored."]
    satisfies = [ref.requirement("asks_find_the_user")]
}

ael.Operation(ref.component("server"), "notify") {
    title = "Notify the user"
    statement = "For each event the user asked to hear about, sends it to every connection in use, or, when none is, to every connection registered as a notifier. When neither exists, it runs the `[notify]` notifiers in order, each for the events it lists, until one succeeds: `system` (the freedesktop notification service on Linux, Notification Center on macOS), `command` (a script that receives the notification as JSON on standard input), or `webhook` (an HTTPS POST of the same JSON). A front end showing the thread the event came from is not notified about it."
    effects = ["io"]
    post = [
        "Nothing leaves the machine unless the user configured a `command` or `webhook` notifier."
        "A notification that no notifier delivered is still in the decision queue, and the failure is a `notify.failed` step in the activity log that names the kind of notifier, never what it printed or where it posted."
        "With no notifier configured only the front ends are told, and nothing is recorded for a notification none took."
    ]
    preserves = [ref.invariant("notifications_never_answer"), ref.invariant("decision_queue_is_complete")]
    satisfies = [ref.requirement("asks_find_the_user")]
}

ael.Config(ref.component("server"), "notify") {
    title = "The `[notify]` table"
    statement = "`events` (which events to notify about, as in `[notifications]`), `idle_after` (how long without input before a focused front end counts as idle, default `5m`), and `notifiers`, an ordered list of tables, each with `kind` (`system`, `command` or `webhook`), `events`, and for `command` its `command` array, for `webhook` its `url` and `secret` (the path of a file that holds the secret, or the name of an environment variable: never the secret itself). The whole `notifiers` value is shown redacted, since a `url` may carry a token. The default is one `system` notifier. The client's `[notifications]` keys keep deciding how a front end in use shows what it is sent: bell, desktop notification and whether to skip the thread on screen."
    set_at = "dynamic"
}

ael.Decision("the_daemon_routes_notifications") {
    title = "The daemon routes notifications"
    statement = "The server decides where each notification goes, from what front ends report about their own use and from `[notify]`. Front ends that want notifications register for them through the wire protocol, so a phone app, a menu bar app or another daemon's front end can take them."
    rationale = "The user wants to be asked when no front end is open, and wants other front ends to be able to take over notifications through an open protocol."
    rejected_alternatives = {
        each_client_notifies_on_its_own = "Nothing is told when no client runs, and two clients both ring for the same ask."
        a_bundled_notification_daemon = "Another process to run and show, for what the operating system and a short script already do."
        notifications_that_answer_by_link = "A link that answers is a credential in a message the user does not control."
    }
    motivated_by = [ref.requirement("asks_find_the_user"), ref.requirement("approval_gates")]
    governs = [ref.component("server"), ref.interface("wire_protocol")]
}

# ---------------------------------------------------------------------------
# Agents use `bot`.
# Everything a person can do with `bot`, a bot can do as far as its access
# allows, so one bot can set up the others.
# ---------------------------------------------------------------------------

ael.Requirement("agents_use_bot") {
    title = "Bots can do what `bot` does"
    statement = "A bot's agent runs the same `bot` command as the user, and botd answers each request as that bot, within its access. Every bot and session starts with a built-in botd skill that says what botd is, which bot it is, what its access allows, and that `bot log` holds its history, and that points to `bot help --agent` for the full command reference. The skill is handed over in the way each harness supports and is never written into the user's project."
    rationale = "The user wants to talk to one bot and have it configure the rest of the system, and wants every bot to know it can search its own record."
}

ael.Invariant("access_changes_need_the_user") {
    title = "Only the user widens access"
    statement = "A change an agent asks for to any bot's `[access]` table, to any `ask_before` list, to a permission mode, or to anything that changes what a session may run, where, or on what instructions (the config schema marks each key free, waiting or never for an agent) waits in the decision queue for the user's answer, whatever the asking bot's file says, and is refused if it would give any bot more access than the asking bot has. A config change from an agent is checked against the schema before it is written, never sets or unsets a key that holds a secret, and every change and refusal is recorded with a diff that shows no secret."
    rationale = "A bot allowed to configure others could otherwise grant itself, or a bot it controls, any power the user withheld."
    category = "security"
    scope = [ref.component("engine"), ref.component("server"), ref.component("config")]
}

ael.Operation(ref.component("engine"), "configure") {
    title = "Change config for a caller"
    statement = "Applies a `bot config set`, `bot config unset` or `bot soul edit` change to a setting, a bot file, a preset or a soul, from the user or an agent: checks it against the caller's `configure` access, its `soul` policy and the config schema, writes the same TOML file the user edits, and records a `config.changed` step with the diff. A change that touches access waits for the user first. Changes to routines and scripts arrive with those features."
    effects = ["io"]
    errors = {
        NotAllowed = "The caller's `configure` does not reach the target. The reply names the key that would allow it."
        Invalid = "The change does not fit the schema. Nothing is written, and the reply names the key and the reason."
    }
    preserves = [ref.invariant("access_changes_need_the_user"), ref.invariant("created_bots_never_exceed_their_maker")]
    satisfies = [ref.requirement("agents_use_bot")]
}

ael.Operation(ref.component("cli"), "log") {
    title = "bot log"
    statement = "Prints the activity log the caller may read, oldest of the selection first: filtered by `--bot`, `--session`, `--thread`, `--task` (with its subtasks), `--kind` (with `*` patterns), `--since` and `--until` (a duration or a date), and `--grep` (full text); `--spans` for one row per span with its duration, `--open` for spans still running, `-f` to follow new rows by asking again each second, because steps are not events and no subscription carries them, `show <id>` for one row in full, and `--json` for scripts. `bot log sql <statement>` runs read-only SQL. `bot log prune --before <date>` deletes steps, never domain events, and only an operator can run it."
    interface = ref.interface("wire_protocol")
    effects = ["io"]
    post = ["Run by an agent, it shows only rows of its own bot and the bots it oversees, or of its own session."]
    preserves = [ref.invariant("clients_see_only_the_wire"), ref.invariant("activity_reads_are_scoped")]
    satisfies = [ref.requirement("everything_is_on_the_record"), ref.requirement("agents_use_bot")]
}

ael.Operation(ref.component("cli"), "backup") {
    title = "bot backup"
    statement = "Writes a backup of the database and its attachments into a new folder: `database.dump`, a `pg_dump` in PostgreSQL's custom format made with `--no-owner --no-acl` in one snapshot, then `attachments/`, a copy of every attachment file. The folder is `[<path>]`, or `backups/botd-<UTC time>/` under the data directory, and is written under a temporary name and renamed when complete. It refuses a folder that exists, and a database that holds no store yet. It runs on the machine that holds the database, with the server running or stopped: with the server stopped and the database managed it starts the cluster for the length of the backup, under the server lock, and stops it again. A held server lock counts as a server only when the server answers on its socket. It uses `pg_dump` from the managed cluster's PostgreSQL, or, for `store.database` as a URL, the one of the server's major version, or the oldest newer one, found in `store.postgres_bin` or the usual places. The cluster's password reaches `pg_dump` only in its environment, and no output holds a password."
    interface = ref.interface("xdg_layout")
    effects = ["io", "blocking"]
    pre = ["The database is reachable, or is the managed cluster, which `bot backup` can start because no server holds the lock."]
    post = [
        "The folder holds every commit up to one moment and no later one, and every attachment file the dump links that was not pruned during the run."
        "A failed run leaves no folder at the final name."
    ]
    errors = {
        Exists = "The folder is already there. Nothing is written."
        NoDatabase = "The managed cluster has not been created yet, `store.database` cannot be reached, or the database holds no store. Nothing is written."
        NoPostgresTools = "`pg_dump` was not found, or is older than the server. The message names the directory searched and `store.postgres_bin`."
    }
    satisfies = [ref.requirement("durable_threads"), ref.requirement("xdg_config_and_storage")]
}

ael.Operation(ref.component("cli"), "restore") {
    title = "bot restore"
    statement = "Restores a backup folder into an empty database and copies its attachments into the data directory's `attachments/`. With the managed database it needs no cluster yet, makes one with a new password, and stops it when it is done. With `store.database` as a URL it loads into that database, which must hold no tables. It copies the attachments, then loads the dump with `pg_restore --no-owner --no-acl --single-transaction`, then takes botd's functions and the advisory locks away from `PUBLIC` again and removes the activity log login's password the dump held. It takes the server lock, and holds it until a failed run has removed what it made, so it refuses while a server runs, and it never replaces or deletes data. It checks each attachment file against the hash in its name and refuses a backup with a file that does not match, and leaves out, with a warning, a name that is not a hash."
    interface = ref.interface("xdg_layout")
    effects = ["io", "blocking"]
    post = ["The database holds what the dump held, or nothing, and the attachment folder holds every file of the backup that matched its name."]
    errors = {
        NotEmpty = "The managed data directory holds anything or its password file exists, or the database has tables. Nothing is changed or removed."
        ServerRunning = "A server, a backup or another restore holds the server lock. Nothing is changed."
        BadBackup = "The folder has no `database.dump`, or an attachment does not match its name. The database is left empty."
    }
    satisfies = [ref.requirement("durable_threads")]
}

ael.Operation(ref.component("cli"), "status") {
    title = "botd status"
    statement = "Prints whether botd and botmemd are installed as services and running, where their sockets and data are, and the database: whether it is managed by botd or the user's own, whether it answers, its version, its folder and socket (managed) or its URL (a server of the user's), and its size. It prints no password. A database it cannot reach shows `running  no` and the reason."
    effects = ["io"]
    satisfies = [ref.requirement("durable_threads")]
}

ael.Decision("agents_use_the_same_bot") {
    title = "Agents use the same `bot` as people"
    statement = "Agents reach the whole of botd through the `bot` command on the local socket, identified by their harness process, instead of through a second set of agent tools that mirrors it. The agent tool endpoint keeps the tools that only make sense inside a turn. The built-in skill points to `bot help --agent`, which is generated from the CLI's own definitions."
    rationale = "One surface means nothing a person can do is missing for a bot, and nothing is built twice or drifts. Claude Code and Codex both have a shell."
    rejected_alternatives = {
        mirrored_agent_tools = "Every `bot` command would need a matching tool, and the two would drift. A generated mirror can come later for a harness with no shell."
        hand_written_skill_reference = "A skill that lists every command goes stale the first time a command changes."
    }
    motivated_by = [ref.requirement("agents_use_bot")]
    governs = [ref.component("server"), ref.component("cli")]
}

# ---------------------------------------------------------------------------
# chief, the first bot.
# A new install has one bot to talk to, and the rest of botd is set up by
# talking to it.
# ---------------------------------------------------------------------------

ael.Requirement("a_bot_from_the_start") {
    title = "A bot to talk to from the first start"
    statement = "On a machine where Claude Code or Codex is installed and signed in, the first start of botd leaves the user one bot, `chief`, that is the default for plain `bot`, `bot attach`, `bot run` and `bot capture`. Nothing else is required. More bots, routines, scripts, memory and settings can be set up by asking chief, by having any agent or shell run `bot`, or by editing the TOML files."
    rationale = "The user wants a bot to work with on the first run, with no file to write first, and wants setting botd up to be a conversation."
}

ael.Invariant("chief_is_written_once") {
    title = "chief's file is written once"
    statement = "botd writes `bots/chief.toml` only at a start that finds no `bots/` directory, and creates the directory in the same step. It never rewrites, restores or recreates the file, so an edit, rename or deletion by the user stands."
    rationale = "A default that comes back after the user removed it, or overwrites what they changed, is hidden work the user did not ask for."
    category = "consistency"
    scope = [ref.component("server"), ref.component("config")]
}

ael.Operation(ref.component("config"), "write_chief") {
    title = "Write chief's file"
    statement = "At server start, before bot files are loaded, writes `bots/chief.toml` when the `bots/` directory does not exist. The file is the one shown in the configuration docs: a description, standing instructions that make chief the place to ask for work and for setup, and its `[access]` table. In the same step it writes `bots/chief.soul.md`, the soul shown in the souls docs."
    interface = ref.interface("config_file")
    effects = ["io"]
    post = [
        "With a `bots/` directory present, nothing is written, whatever it holds."
        "The file is created atomically, so a crash leaves no file or the whole file, and the next start writes it only if the directory is still absent."
    ]
    preserves = [ref.invariant("chief_is_written_once")]
    satisfies = [ref.requirement("a_bot_from_the_start")]
}

ael.Decision("chief_is_a_plain_bot_file") {
    title = "chief is an ordinary bot file"
    statement = "chief is the bot file botd writes on first start, and `[bots] default` is `chief` unless the user sets it. The file names no model, so chief runs on the first enabled profile. Its `[access]` lets it configure itself, every bot, routines, scripts and settings, create bots, reach every bot, oversee the bots below it and manage sessions. No code checks a bot's name: chief has only the access its file gives it, `access_changes_need_the_user` holds for it like any other bot, and the user may edit, rename or delete it."
    rationale = "A real file keeps the promise that everything is out in the open, gives the user a working example of a bot file, and lets setup run through the same checked `bot` surface as everything else."
    rejected_alternatives = {
        built_in_bot = "A bot defined in code could not be read or edited where the other bots are, and its access would be a rule outside the files."
        no_default_bot = "The user would have to write a bot file before botd did anything a bot does."
        named_coordinator = "Every bot is the coordinator of the tasks handed to it, so a bot named coordinator makes the word ambiguous in the docs, the TUI and bots' own instructions."
        setup_wizard = "A fixed list of questions in the CLI repeats what chief can do in conversation, and goes stale as settings grow."
    }
    motivated_by = [ref.requirement("a_bot_from_the_start"), ref.requirement("agents_use_bot")]
    governs = [ref.component("server"), ref.component("config")]
}

# ---------------------------------------------------------------------------
# Quick questions.
# A question that needs no bot gets an answer in the terminal, and stays a
# session the user can come back to.
# ---------------------------------------------------------------------------

ael.Requirement("quick_questions") {
    title = "Quick questions without a bot"
    statement = "The user can ask a question from a terminal or a launcher with one command and get the answer printed, without handing anything to a bot. They choose, in config or per question, whether the command exits after the answer, waits for another question, or opens the TUI, where the question runs, and which kinds of tool it may use. Every question is kept as a session that can be listed, searched and continued later, from the command line or the TUI."
    rationale = "Many questions are not work for a bot: how a tool works, what an error means, what a project does. They should cost one command and no ceremony, and still be on record."
}

ael.Requirement("any_session_can_be_resumed") {
    title = "Any session can be resumed"
    statement = "The user can list the plain sessions on a host, newest first, filter them and search what was said in them, and continue any one by its id or a unique prefix of it, from `bot ask` or in the TUI."
    rationale = "A session that cannot be found again from the command line is lost to anyone who does not keep its id."
}

ael.Operation(ref.component("cli"), "ask") {
    title = "bot ask"
    statement = "Starts a plain session from `[ask]` (or the profile `[ask] profile` names), sends the question from the arguments or standard input, and prints the reply as it arrives. `[ask] mode`, or `--mode`, says what follows the first reply: `once` exits, `continue` reads another question from the terminal until an empty line or end of input, `tui` opens the TUI on the session (`-i` is `--mode tui`). `--continue` continues the newest session `bot ask` started (`-c` stays the configuration flag of every command), and `-r <id>` continues any plain session. With `[ask] run_in = \"scratch\"` the session belongs to the `asks` project and runs in its own folder under `asks/`; with `here`, or `--here`, it runs in the project around the current directory, found as `bot new` finds it, and `--here` adds `read` to its tools. Tool calls, the session id and how to continue go to standard error."
    interface = ref.interface("wire_protocol")
    effects = ["io"]
    post = [
        "When standard output is not a terminal, it prints only the finished reply, as plain text, once the turn settles."
        "In `once` mode it exits with success when the turn completes and with failure when the turn fails or is interrupted."
        "In `once` mode a harness approval or question is declined, and the reply says what was declined. In `continue` and `tui` modes it enters the decision queue like any other."
        "It starts a local server when none is running and auto-start is enabled."
    ]
    errors = {
        Unreachable = "No route to the host worked. Nothing was started and the exit status is a failure."
        UnknownSession = "`-r` named no plain session, or a prefix that matches more than one."
        ToolsNotHeld = "The harness cannot hold the agent to the ask's tools. Nothing was started, and the message names the tools and the harness."
    }
    preserves = [ref.invariant("clients_see_only_the_wire"), ref.invariant("commands_are_idempotent")]
    satisfies = [ref.requirement("quick_questions"), ref.requirement("any_session_can_be_resumed")]
}

ael.Operation(ref.component("cli"), "sessions") {
    title = "bot sessions"
    statement = "Lists the plain sessions on the default or named host, newest activity first, with each one's id, title, project and last activity: `--asks` for only those `bot ask` started, `--project <dir>` for one project, `--grep <text>` to search what was said through the activity log, and `--json` for scripts."
    interface = ref.interface("wire_protocol")
    effects = ["io"]
    post = ["Run by an agent, it lists plain sessions only when its bot's `sessions` is `manage`, and then every one that is not archived."]
    preserves = [ref.invariant("clients_see_only_the_wire")]
    satisfies = [ref.requirement("any_session_can_be_resumed")]
}

ael.Operation(ref.component("cli"), "session") {
    title = "bot session"
    statement = "Run by a bot's agent, reads (`show`), messages (`send`) and stops (`stop`) one plain session by its id, through one `agent_command` request each. It is for agents: run by the user it refuses and points to `bot attach --session` and `bot ask -r`."
    interface = ref.interface("wire_protocol")
    effects = ["io"]
    post = ["A refusal prints the sentence the engine gave, which names the `sessions` key that would allow the call, and the command exits with failure."]
    preserves = [ref.invariant("clients_see_only_the_wire")]
    satisfies = [ref.requirement("bots_work_together")]
}

ael.Operation(ref.component("cli"), "paths") {
    title = "bot paths"
    statement = "Prints the five XDG base directories botd uses and every file or folder of its layout by name with its absolute path and whether it exists, as text or with `--json`, from the same paths the daemon resolves, with the URL of the user's own database in place of the managed folder when `store.database` names one. It reads the configuration for that one key and prints every path when the configuration does not load, needs no daemon and works on this machine only."
    effects = ["io"]
    satisfies = [ref.requirement("durable_threads")]
}

ael.Decision("asks_are_sessions") {
    title = "An ask is a plain session"
    statement = "`bot ask` starts an ordinary plain session with settings from `[ask]`, marked as started by `bot ask` so it can be found again. There is no separate kind of conversation for asks: they are stored, logged, listed, resumed and shown like any session. An ask goes to no bot, so it gets no priming, records nothing in memory and files no task. Asks with no project belong to one project, `asks`, rooted at `$XDG_DATA_HOME/botd/asks/`, and each runs in its own folder there, so one ask never sees another's files."
    rationale = "The user wants every question on record and resumable like any session. One kind of conversation keeps the store, the wire protocol and every front end as they are."
    rejected_alternatives = {
        separate_ask_kind = "A second kind of conversation would need its own storage, listing and resume, and front ends would have to learn it."
        ask_through_chief = "A question that goes through a bot costs a priming and a turn of the bot's thread, and lands in the bot's memory and tasks, which the user said quick questions should not."
        call_the_harness_directly = "Running the harness from `bot` without the daemon would leave the question out of the history and the activity log, and could not be resumed from another front end."
        ephemeral_asks = "Throwing asks away saves little and breaks the promise that every session can be found again."
    }
    motivated_by = [ref.requirement("quick_questions"), ref.requirement("any_session_can_be_resumed"), ref.requirement("ordinary_threads_stay_first_class")]
    governs = [ref.component("cli"), ref.component("engine")]
}

ael.Decision("tool_kinds_are_harness_neutral") {
    title = "Tool limits are named in botd's terms"
    statement = "A profile and `[ask]` list the kinds of tool an agent may use: `web`, `read`, `edit` and `shell`. Each harness adapter maps the list to its CLI's own controls when it opens a session. A thread whose harness cannot hold the agent to the list does not start, and the refusal names the kinds it could not hold. botd never emulates a limit by watching tool calls."
    rationale = "The same profile must mean the same thing on Claude Code and on Codex, and a limit botd only pretends to keep is worse than none."
    rejected_alternatives = {
        harness_tool_names = "Lists of a harness's own tool names would tie each profile to one harness and break when the harness renames a tool."
        emulated_limits = "Denying tool calls after the fact leaves the agent trying tools it was never meant to have, and fails open when a new tool appears."
    }
    motivated_by = [ref.requirement("quick_questions")]
    governs = [ref.component("config"), ref.component("cli"), ref.component("harness_api")]
}

ael.Decision("soul_is_declared_not_remembered") {
    title = "A bot's soul is a config file, not a memory"
    statement = "A bot's soul is `bots/<name>.soul.md`, or the file its `soul` key names, read from the config directory at each turn and placed first, ahead of the instructions and the priming. It reaches the model as the user's instructions, not as evidence. It never goes to the memory server."
    rationale = "The soul is who the user declared the bot to be, so it lives with the bot file, survives a change of memory server, and changes only in the open. What a bot learns about itself stays in memory as traits, which it may propose to move into the soul."
    rejected_alternatives = {
        soul_as_pinned_memory = "Would tie the bot's identity to one memory server, mark it as evidence rather than instruction, and let it fade or be forgotten."
        soul_inside_the_bot_file = "A long Markdown text in a TOML string is hard to read and edit, and cannot be shared between bots."
        bot_edits_its_soul_freely = "A bot could drift from who the user wants it to be with no one seeing it happen."
    }
    motivated_by = [ref.requirement("bots_have_souls")]
    governs = [ref.component("engine"), ref.component("config")]
}

ael.Operation(ref.component("engine"), "start_bot_turn_with_soul") {
    title = "Start a bot's turn with its soul"
    statement = "Before each turn of a thread a bot runs in, reads the bot's soul file and puts it first in the prompt, then the bot's instructions, then the priming, then the event. Worker threads the bot starts get no soul."
    effects = ["io"]
    post = [
        "A missing default soul file means no soul. A missing file that the `soul` key names is an error that names the file."
        "A soul over 16,000 characters is never cut: the turn runs with no soul, and the error names the file."
        "A change the bot makes to its own soul is written only as its `[access] soul` setting allows, and each change, with its diff, is recorded in the activity log."
    ]
    satisfies = [ref.requirement("bots_have_souls")]
}
