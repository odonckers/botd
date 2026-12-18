import ael
import ael.ref

# ---------------------------------------------------------------------------
# Many daemons: addresses for people and bots, where every message came from,
# links between daemons, and daemons that several people share.
# ---------------------------------------------------------------------------

ael.Requirement("one_address_everywhere") {
    title = "One address for every person and bot"
    statement = "Every person and every bot has one address, `name@daemon`, such as `chief@owen-mac` or `support@acme`, that every daemon and every front end uses to name them: in messages, events, steps, decisions, artifacts and access rules."
    rationale = "The user will run daemons on more than one machine and talk to bots on daemons other people run. Without one identifier for everyone, nobody can tell who sent what, and access rules cannot name a bot or a person on another daemon."
}

ael.Requirement("know_who_sent_it") {
    title = "Every message says who sent it and for whom"
    statement = "For every message, task, capture, decision answer and artifact, a person or bot can see who wrote it, how it came in (typed in a front end on a named device, sent by a bot's tool call, run by a routine, a script or a webhook, or carried by a daemon link), and the chain of people and bots it acts for, starting with a person, a routine or a schedule."
    rationale = "The user wants to tell a message they typed from one their bot wrote for them, and both from one a routine or another person's bot sent, on every daemon the message passes through."
}

ael.Requirement("bots_across_daemons") {
    title = "Bots on different daemons work together"
    statement = "A bot on one daemon can message, hand a task to and escalate to a bot on another daemon, and get the replies and outcomes back, when the two daemons are linked and both sides' access allows it."
    rationale = "The user runs botd on a laptop and on an always-on home server, and wants their own bots to reach a team's bots on a daemon the team runs."
}

ael.Requirement("shared_bots") {
    title = "Several people share a bot"
    statement = "A daemon can have several members. A bot on it can be messaged by every member its file allows, and every member's front end follows its threads live and sees who wrote each message."
    rationale = "A team wants one bot everybody can talk to, with each person watching the replies in the front end they prefer, a TUI for one and a graphical app for another."
}

# ---- Invariants ---------------------------------------------------------------

ael.Invariant("origins_are_set_by_the_daemon") {
    title = "The daemon, not the sender, says where a message came from"
    statement = "A daemon fills in the origin of every message, task, capture, decision answer, artifact, event and step it commits from what it authenticated: the member and device of a front-end connection, the thread token of an agent tool call, the bot of an agent on the local socket, the routine, script or webhook that ran, or the link a message arrived on. A field a client or an agent sends that claims another author or chain is ignored. Across a link, a daemon vouches only for addresses at its own name: what it says about an earlier step on a third daemon is kept as that daemon reported it and marked as relayed."
    rationale = "An origin anyone can write is worth nothing. The only facts a daemon can stand behind are the ones it checked itself."
    category = "security"
    scope = [ref.component("server"), ref.component("engine"), ref.component("store")]
}

ael.Invariant("daemon_names_are_bound_to_keys") {
    title = "A daemon's name is bound to its key"
    statement = "Each daemon has a key pair, made at first start and kept in an owner-only file, and its name is an address only together with that key. A linked daemon, a paired device and a member's client pin the key they saw at linking or pairing and refuse a daemon that presents another key under the same name."
    rationale = "A name alone can be claimed by any machine. An address that another daemon could take over would let it read and send as someone else's bots."
    category = "security"
    scope = [ref.component("server"), ref.component("client")]
}

ael.Invariant("cross_daemon_reach_is_checked_on_both_sides") {
    title = "Both daemons check a message between them"
    statement = "A message, hand-off or escalation to a bot on another daemon leaves only when the sending bot's access names that address or a group that holds it, and the link allows it. The receiving daemon checks it again against its link rules and the receiving bot's access before it commits it, and a refusal on either side is an event on that side that the sender is told about. Hop counts carry across links, so `bots.max_hops` bounds a chain that crosses daemons."
    rationale = "Each daemon answers to its own owners. Neither can let in or send out more than its own files allow, and a loop between two daemons must stop like a loop on one."
    category = "security"
    scope = [ref.component("server"), ref.component("engine")]
}

ael.Invariant("links_carry_only_messages") {
    title = "A link carries only messages and their results"
    statement = "A daemon link carries messages, hand-offs, escalations, their replies and the outcomes of handed-off tasks, each with its origin. It never carries memory, the activity log, configuration, decisions to answer, thread tokens, device tokens or provider credentials, and a remote bot's turn always runs on the daemon that owns the bot."
    rationale = "Linking two daemons must not mix their owners' accounts, records or memory. A link that could carry more would turn every link into a way to read or spend someone else's."
    category = "security"
    scope = [ref.component("server"), ref.component("engine")]
}

ael.Invariant("members_reach_only_what_bots_allow") {
    title = "A member reaches only the bots that let them in"
    statement = "On a daemon with several members, a member's connection lists, reads, messages, hands tasks to and answers decisions for a bot only as that bot's `[access] people` allows, and sees nothing of a bot that does not name them. The daemon's owners can do everything, as the one user of a one-member daemon does today."
    rationale = "A shared daemon holds bots meant for different groups of people. A member who can see every bot can read work that was never meant for them."
    category = "security"
    scope = [ref.component("server"), ref.component("engine")]
}

# ---- State ------------------------------------------------------------------

ael.State(ref.component("server"), "identity") {
    title = "The daemon's name and key"
    statement = "The daemon's name, set by `[server] name` and by default the machine's host name, and its key pair. The public key's fingerprint is shown by `botd status`, and the private key is an owner-only file beside the server's TLS key."
    form = "store"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    preserves = [ref.invariant("daemon_names_are_bound_to_keys"), ref.invariant("secrets_are_owner_only_files")]
}

ael.State(ref.component("server"), "members") {
    title = "Members of the daemon"
    statement = "The people who may use the daemon: for each, a name that is the local part of their address, whether they are an owner, and the devices paired to them. A new daemon has one member, the user who runs it, as its owner."
    form = "store"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    preserves = [ref.invariant("members_reach_only_what_bots_allow"), ref.invariant("secrets_are_owner_only_files")]
}

ael.State(ref.component("server"), "links") {
    title = "Linked daemons"
    statement = "The daemons this one is linked to: for each, its name, its pinned key, the routes to reach it (a TCP address or a bridge command), the token hash it presents, which of its addresses may reach which local bots, when it linked and when it last connected. Pending link codes live here until used or expired."
    form = "store"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    preserves = [ref.invariant("daemon_names_are_bound_to_keys"), ref.invariant("secrets_are_owner_only_files")]
}

# ---- Operations ---------------------------------------------------------------

ael.Operation(ref.component("server"), "manage_links") {
    title = "Link and unlink daemons"
    statement = "Creates a one-time link code, exchanges a presented code for a link between two daemons, lists links with `bot links`, and removes them. Linking works like pairing a device: the two daemons prove the code against each other's TLS certificates and daemon keys, pin both, and each issues the other a link token."
    interface = ref.interface("wire_protocol")
    writes = [ref.component("server").state("links")]
    effects = ["io"]
    pre = ["Creating a code and removing a link require an owner."]
    post = [
        "A link code works once and expires after five minutes."
        "A new link lets no address reach any bot until an owner names, on each side, which remote addresses may reach which local bots."
        "Removing a link closes its connections at once, and the other daemon refuses the removed link's token."
    ]
    errors = {
        InvalidCode = "The code is unknown, used or expired. Attempts are rate limited."
        KeyChanged = "The other daemon presents a key that differs from the one pinned for its name. Nothing is sent until an owner links again."
    }
    preserves = [ref.invariant("daemon_names_are_bound_to_keys"), ref.invariant("remote_connections_are_authenticated_and_encrypted")]
    satisfies = [ref.requirement("bots_across_daemons")]
}

ael.Operation(ref.component("server"), "relay") {
    title = "Send and receive across a link"
    statement = "Sends a message, hand-off or escalation whose receiver is at another daemon's name over that daemon's link, and accepts the same from a linked daemon, committing each as a command on the receiving bot's stream with its origin and hop count. Replies and outcomes return the same way. A message that cannot be sent waits as a pending effect and is sent when the link is back."
    interface = ref.interface("wire_protocol")
    calls = [ref.component("engine").operation("message_bot"), ref.component("engine").operation("hand_off_task"), ref.component("engine").operation("escalate")]
    reads = [ref.component("server").state("links")]
    effects = ["io"]
    pre = ["Every item carries a command id unique on its sending daemon, so a retried item is stored once."]
    post = [
        "An item is committed only after the link token and the pinned key verified, the link allows the sending address, and the receiving bot's access allows it."
        "The origin committed names the sending address, the link it came on and the chain as the sending daemon reported it."
    ]
    errors = {
        NotLinked = "No link to the named daemon. The sender is told the address it used."
        NotAllowed = "The link or the receiving bot's access does not let the sender in. The refusal is an event on both sides."
        TooManyHops = "The chain passed `bots.max_hops`. An attention item is raised on the daemon that refused it."
    }
    preserves = [
        ref.invariant("cross_daemon_reach_is_checked_on_both_sides")
        ref.invariant("links_carry_only_messages")
        ref.invariant("origins_are_set_by_the_daemon")
        ref.invariant("commands_are_idempotent")
        ref.invariant("effects_survive_crashes")
    ]
    satisfies = [ref.requirement("bots_across_daemons"), ref.requirement("know_who_sent_it"), ref.requirement("one_address_everywhere")]
}

ael.Operation(ref.component("server"), "manage_members") {
    title = "Add and remove members"
    statement = "Adds a member with a one-time invite code that pairs their first device to them, lists members with `bot members`, makes a member an owner or not, and removes members. A member pairs more devices to themselves as the user pairs devices today."
    interface = ref.interface("wire_protocol")
    writes = [ref.component("server").state("members"), ref.component("server").state("device_registry"), ref.component("server").state("connections")]
    effects = ["io"]
    pre = ["Only an owner adds, promotes or removes a member."]
    post = [
        "Adding a second member is refused while any provider instance is signed in with a personal plan, or while `[memory] server` is botmemd, and the refusal names what to change."
        "Removing a member revokes their devices and closes their connections at once. What they wrote stays on the record under their address."
        "A daemon always keeps at least one owner."
    ]
    errors = {
        PlanLogin = "A provider instance runs on a personal plan login, which serves only the person who signed in. Use an API key or a cloud account first."
        SinglePersonMemory = "botmemd serves one person. Point `[memory] server` at a server built for several readers first."
        LastOwner = "The daemon would have no owner."
    }
    preserves = [ref.invariant("members_reach_only_what_bots_allow")]
    satisfies = [ref.requirement("shared_bots"), ref.requirement("one_address_everywhere")]
}

# ---- Config -------------------------------------------------------------------

ael.Config(ref.component("server"), "daemon_name") {
    title = "server.name"
    statement = "The name after the `@` in every address on this daemon, which is also the name clients show for the server: lowercase letters, digits and `-`, at most 64. Empty means the machine's host name, lowercased and cut at its first `.`. Changing it changes every address on the daemon, and after the daemon has linked to others it breaks those links until they are made again."
    set_at = "boot"
}

ael.Config(ref.component("engine"), "bot_people") {
    title = "`people` in a bot file's `[access]` table"
    statement = "Which members may use the bot on a daemon with several members, as a table from a member name, a member address or `members` to one of `read` (list it and follow its threads), `message` (also message it and capture to it), `task` (also hand it tasks) or `decide` (also answer its decisions). Owners always have `decide`. The default is empty, so on a shared daemon a new bot is open only to the owners."
    set_at = "dynamic"
}

# ---- Flow ---------------------------------------------------------------------

ael.Flow("link_two_daemons") {
    title = "Link two daemons"
    statement = "How two daemons, run by the same person or by different people, come to trust each other without a relay."
    mode = "pipeline"
    trigger = "An owner of one daemon runs `bot link` or picks Link daemon in a front end."
    steps = [
        ael.Step(ref.component("server").operation("manage_links")) { action = "Create a one-time code and show it with the daemon's name, address and key fingerprint." }
        "An owner of the other daemon runs `bot link add` with the address and the code."
        ael.Step(ref.component("server").operation("manage_links")) { action = "Each daemon proves the code against the other's certificate and key, pins both, and issues the other a link token." }
        "An owner on each side names which remote addresses may reach which local bots, as `talk_to`, `delegate_to` and `people` entries."
    ]
    satisfies = [ref.requirement("bots_across_daemons")]
    preserves = [ref.invariant("daemon_names_are_bound_to_keys"), ref.invariant("remote_connections_are_authenticated_and_encrypted")]
}

# ---- Decisions ------------------------------------------------------------------

ael.Decision("addresses_are_name_at_daemon") {
    title = "Addresses are `name@daemon`, backed by the daemon's key"
    statement = "A person or bot is named `name@daemon`. The daemon part is a name its owner chose, made unique by the key it is pinned with wherever it is linked or paired."
    rationale = "People read and type these addresses in bot files, access rules and `bot log` filters, so they must be short and plain. The key, not the name, carries the trust, so no registry or certificate authority is needed."
    rejected_alternatives = {
        bare_key_fingerprints = "Unreadable in a bot file or a log, and no one can tell two bots apart by sight."
        uuids_per_person_and_bot = "Unique but meaningless, and still needs a way to say which daemon holds them."
        email_addresses = "Ties identity to a mail provider and says nothing about which daemon runs a bot."
        a_global_registry = "Needs a hosted service someone must run and trust, which botd does not have."
    }
    motivated_by = [ref.requirement("one_address_everywhere"), ref.invariant("daemon_names_are_bound_to_keys")]
    governs = [ref.component("server"), ref.component("engine"), ref.interface("wire_protocol"), ref.interface("event_log_format")]
}

ael.Decision("daemons_link_pairwise") {
    title = "Daemons link to each other directly, in pairs"
    statement = "Two daemons that should talk are linked once, directly, with a one-time code, over the same routes a front end uses: TCP with pinned TLS, or a bridge command such as SSH. There is no hub, and a daemon talks only to daemons it is linked to."
    rationale = "It reuses device pairing, needs no service in the middle, and keeps each link a thing an owner made on purpose and can remove. A tailnet or SSH gives reachability, and botd still checks keys and tokens itself."
    rejected_alternatives = {
        a_hosted_relay = "Needs infrastructure someone must run and trust, and breaks the promise of no relay."
        open_federation_by_dns = "Any daemon on the internet could try to reach any other, and each would need spam and abuse controls."
        a_shared_database = "Two owners would have to trust each other with everything, and the record would stop being one daemon's own."
        trust_the_tailnet = "Ties botd to one network product and lets anything on the tailnet act as a linked daemon."
    }
    motivated_by = [ref.requirement("bots_across_daemons"), ref.invariant("no_unsolicited_egress")]
    governs = [ref.component("server")]
}

ael.Decision("shared_daemons_run_on_team_accounts") {
    title = "A daemon several people use runs on a team's account"
    statement = "A daemon with more than one member runs its bots on an API key or a cloud account its owners hold, never on a personal plan login. A personal daemon keeps its owner's plan. When one person's bot talks to a team's bot, each turn runs on the account of the daemon that owns the bot."
    rationale = "A plan login serves only the person who signed in, and sharing one among several people can get the account suspended. Running each bot's turns where the bot lives keeps every account with its owner and every bot's memory and record in one place."
    rejected_alternatives = {
        each_senders_own_login = "Each person's turns would run on their own daemon, so the shared bot's memory, threads and record would split across machines."
        a_shared_plan_login = "Breaks the provider's terms."
    }
    motivated_by = [ref.requirement("shared_bots"), ref.constraint("provider_account_terms")]
    governs = [ref.component("server"), ref.component("provider_api"), ref.component("config")]
}
