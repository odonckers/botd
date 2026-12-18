import ael
import ael.ref

# ---------------------------------------------------------------------------
# Network: the wire protocol (R4), the server's listeners, authentication and
# fan-out (R3), and the client runtime (R2).
# ---------------------------------------------------------------------------

ael.Interface("wire_protocol") {
    title = "botd wire protocol"
    statement = "A bidirectional message protocol over any ordered byte stream. Each frame is a 4-byte big-endian length followed by one JSON object. A connection starts with a hello exchange that fixes the protocol version, authenticates, and tells the client the server's log id and highest committed sequence, then carries requests and responses matched by id, subscriptions that deliver a snapshot followed by sequenced events, ephemeral stream frames, credits and heartbeats."
    mechanism = "wire"
    compatibility = "One integer protocol version, sent in hello. Within a version, fields and message types are only added, and both ends ignore unknown fields and unknown event types. A version the other end does not support ends the connection with an error that says which side must update."
    delivery = "Per subscription: ordered and at-least-once across reconnects. Each event frame carries its own sequence and the sequence of the previous event delivered on that subscription, so a client can tell a missing event from one the subscription does not include. Ephemeral frames are best effort."
    preserves = [
        ref.invariant("client_state_is_snapshot_plus_events")
        ref.invariant("commands_are_idempotent")
        ref.invariant("server_buffering_is_bounded")
    ]
}

ael.Interface("agent_tools") {
    title = "Agent tool endpoint"
    statement = "An MCP endpoint, served over HTTP on a loopback address, through which an agent running in a thread can start, message and watch worker threads, raise and withdraw decisions for the user, report task status, create subtasks, file captures, attach artifacts, search and read tasks (`search_tasks`, `read_task`), run and propose scripts (`run_script`, `propose_script`), reach other bots as their bot's access allows (`list_bots`, `message_bot`, `hand_off_task`, `escalate`, `create_bot`), open and steer sessions and other threads (`start_session`, `read_thread`, `message_thread`, `stop_thread`) and schedule wake-ups. Each thread gets its own bearer token, minted when its provider session opens and void when the session closes. A token acts only as its thread: in that thread's project, and for a bot's standing thread also in the projects of its open tasks."
    mechanism = "wire"
    compatibility = "Tool names and input schemas are only added to. A turn keeps working when the endpoint is unreachable."
}

ael.Invariant("client_state_is_snapshot_plus_events") {
    title = "Client state is a snapshot plus ordered events"
    statement = "What a client shows for a subscription is the snapshot it received at sequence N folded with every event after N in order. A client that detects a gap, is told its cursor is too old, or finds that the server's log id differs from the one its state came from or that its cursor is beyond the server's highest sequence, discards the state and takes a new snapshot."
    rationale = "This is the whole correctness argument for several clients converging. Any other way for state to reach a client is a way for two clients to disagree."
    category = "consistency"
    scope = [ref.component("client"), ref.component("server"), ref.interface("wire_protocol")]
}

ael.Invariant("server_buffering_is_bounded") {
    title = "Per-connection buffering is bounded"
    statement = "The server holds a bounded amount of undelivered data per connection. Ephemeral frames are sent only against credits the client granted, and a connection that falls too far behind on durable events is told to resynchronize instead of being buffered for."
    rationale = "A phone on a slow link must not make a server on a home machine grow without limit or slow other clients."
    category = "budget"
    scope = [ref.component("server"), ref.interface("wire_protocol")]
}

ael.Invariant("remote_connections_are_authenticated_and_encrypted") {
    title = "Client TCP connections are authenticated and encrypted"
    statement = "Every wire-protocol connection over TCP runs over TLS with the server's own certificate and presents a device token, or during pairing a pairing code, before any other message is answered. A client refuses a server whose certificate differs from the one pinned at pairing. The agent tool endpoint is separate: it listens only on loopback and requires a thread token on every request."
    rationale = "A LAN is not trusted, and a device token sent in clear text or to an impostor is a full compromise of the user's agents."
    category = "security"
    scope = [ref.component("server"), ref.component("client")]
}

ael.Invariant("local_socket_is_owner_only") {
    title = "The local socket is owner-only"
    statement = "The Unix socket and its directory are accessible only to the user who runs the server; on Windows the named pipe's access list grants only that user, and it refuses remote clients. A connection on it needs no token. The server reads the peer's process id from the socket or pipe: a peer that belongs to a provider process tree the server started (its process group or a descendant, or a member of its job object on Windows) is treated as that thread's agent, with no operator rights: each of its wire requests is checked against the access of its bot, or of its session for a plain session, it reads only its own record, and it can never answer a decision. Any other peer is an operator."
    rationale = "Other local users must not reach the socket. Agents run as the same user and can run `bot`, so without the peer check an agent could answer its own approvals and empty the decision queue. An agent in full-access mode can still act as the user in other ways, and the docs must say so."
    category = "security"
    scope = [ref.component("server")]
}

ael.Invariant("secrets_are_owner_only_files") {
    title = "Secrets are owner-only files"
    statement = "The server's private key, device token hashes and a client's saved device tokens are stored in files readable only by the owner, and tokens are never written to logs or to the event log."
    rationale = "These files are what an attacker needs to impersonate a device or the server."
    category = "security"
    scope = [ref.component("server"), ref.component("client")]
}

# ---- Server -----------------------------------------------------------------

ael.State(ref.component("server"), "connections") {
    title = "Live connections"
    statement = "Each attached client with its device identity, role, subscriptions, last delivered sequence per subscription and remaining credits."
    form = "model"
    persistence = "memory"
    access = "owner_only"
    concurrency = "single_owner"
    preserves = [ref.invariant("server_buffering_is_bounded")]
}

ael.State(ref.component("server"), "device_registry") {
    title = "Paired devices"
    statement = "The devices allowed to connect over TCP: a label, the member it belongs to, a role (operator or observer), a token hash, when it paired and when it last connected. Pending pairing codes live here until used or expired."
    form = "store"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    preserves = [ref.invariant("secrets_are_owner_only_files")]
}

ael.State(ref.component("server"), "instance_lock") {
    title = "Server instance lock and runtime record"
    statement = "An exclusive lock on a file beside the database, held for the life of the server process and released by the operating system when it exits, so two servers can never open one database. Separately, a record in the runtime directory of the server's process id, socket path and TCP address, which local commands read to find it."
    form = "store"
    persistence = "disk"
    access = "shared_read"
    concurrency = "single_owner"
}

ael.Operation(ref.component("server"), "accept") {
    title = "Accept and authenticate a connection"
    statement = "Performs the hello exchange on a new stream from the local socket, a bridge or TCP, checks the protocol version, authenticates the device where the transport requires it, and registers the connection."
    interface = ref.interface("wire_protocol")
    reads = [ref.component("server").state("device_registry")]
    writes = [ref.component("server").state("connections")]
    effects = ["io"]
    post = [
        "A connection on the local socket or a bridge needs no token, because the operating system already authenticated the user. It is an operator unless its peer process belongs to a provider session, in which case it is that thread's agent and its requests are checked against its bot's access."
        "The hello reply carries the log id and the highest committed sequence."
        "A TCP connection is registered only after its device token verified."
    ]
    errors = {
        VersionMismatch = "No common protocol version. The reply names both versions and which side is older, then the connection closes."
        Unauthenticated = "Missing, unknown or revoked device token. The connection closes after a fixed delay."
        NotReady = "The server is still recovering. The client should retry shortly."
    }
    preserves = [
        ref.invariant("remote_connections_are_authenticated_and_encrypted")
        ref.invariant("local_socket_is_owner_only")
    ]
}

ael.Operation(ref.component("server"), "serve_requests") {
    title = "Serve requests"
    statement = "Maps each request to an engine command or query, enforces the connection's role, and returns the outcome under the request id."
    interface = ref.interface("wire_protocol")
    calls = [
        ref.component("engine").operation("dispatch")
        ref.component("engine").operation("submit_task")
        ref.component("engine").operation("capture")
        ref.component("engine").operation("attach_artifact")
        ref.component("engine").operation("archive_task")
        ref.component("engine").operation("search_tasks")
        ref.component("engine").operation("curate_memory")
        ref.component("engine").operation("read_activity")
        ref.component("engine").operation("prune_activity")
        ref.component("engine").operation("run_script")
        ref.component("engine").operation("fire_routine")
    ]
    reads = [ref.component("server").state("connections")]
    post = [
        "An observer's request that would change state is refused before it reaches the engine."
        "A request type missing from the role table is refused, so a new request is denied until someone decides who may send it."
    ]
    errors = {
        Forbidden = "The connection's role does not allow this request."
    }
    preserves = [ref.invariant("commands_are_idempotent")]
}

ael.Operation(ref.component("server"), "publish") {
    title = "Subscribe and publish"
    statement = "Serves subscriptions: the shell (the decision queue, bots with their tasks, projects and thread summaries), one thread's transcript window, server status (providers, config, devices), and ephemeral streams for a thread or a terminal."
    interface = ref.interface("wire_protocol")
    writes = [ref.component("server").state("connections")]
    pre = ["A subscribe request may carry the last sequence the client applied."]
    post = [
        "The server starts listening for live events before it reads the snapshot, so no event between the two is lost."
        "With a recent cursor the client gets only the events after it. With none, or one too far behind, it gets a snapshot and then events."
        "Snapshots carry no tool output bodies. A client fetches a body or subscribes to live output when it shows that row."
        "The shell subscription carries summary-level events only: a thread's title, status, counts and last activity, not its transcript events."
        "A client that subscribes to an ephemeral stream in progress first gets what the stream has buffered."
        "Configuration is published with every value the schema marks secret replaced by a placeholder."
    ]
    preserves = [
        ref.invariant("client_state_is_snapshot_plus_events")
        ref.invariant("server_buffering_is_bounded")
    ]
}

ael.Operation(ref.component("server"), "manage_devices") {
    title = "Pair and revoke devices"
    statement = "Creates a one-time pairing code, exchanges a presented code for a device token, lists devices, and revokes them."
    interface = ref.interface("wire_protocol")
    writes = [ref.component("server").state("device_registry"), ref.component("server").state("connections")]
    effects = ["io"]
    pre = ["Creating a code and revoking a device require an operator connection."]
    post = [
        "A pairing code works once and expires after five minutes."
        "Pairing succeeds only when the client's proof matches the server's own certificate, so the user does not have to compare fingerprints by hand."
        "Revoking a device closes its live connections at once."
        "Creating a code says that a paired device runs turns on the daemon's provider accounts and is for the use of the member it is paired to."
        "A device belongs to one member, and every message sent from it names that member and the device."
    ]
    errors = {
        InvalidCode = "The code is unknown, used or expired. Attempts are rate limited."
    }
    preserves = [
        ref.invariant("remote_connections_are_authenticated_and_encrypted")
        ref.invariant("secrets_are_owner_only_files")
    ]
}

ael.Operation(ref.component("server"), "serve_agent_tools") {
    title = "Serve agent tools"
    statement = "Accepts tool calls from provider agents, resolves the thread token to its thread, and maps each tool to an engine operation run as that thread."
    interface = ref.interface("agent_tools")
    calls = [
        ref.component("engine").operation("start_worker")
        ref.component("engine").operation("raise_decision")
        ref.component("engine").operation("report_task")
        ref.component("engine").operation("deliver_to_thread")
        ref.component("engine").operation("create_subtask")
        ref.component("engine").operation("file_capture")
        ref.component("engine").operation("attach_artifact")
        ref.component("engine").operation("search_tasks")
        ref.component("engine").operation("run_script")
        ref.component("engine").operation("propose_script")
    ]
    effects = ["io"]
    pre = ["The request carries a thread token that the engine minted and has not voided."]
    post = [
        "A tool can never answer a decision, change configuration or pair a device."
        "An unknown or voided token is refused, and the refusal does not fail the agent's turn."
    ]
    preserves = [ref.invariant("requests_are_never_auto_answered"), ref.invariant("work_is_traceable_to_a_task")]
}

ael.Config(ref.component("server"), "listen") {
    title = "server.listen"
    statement = "TCP addresses the server listens on, in addition to the local socket. Empty means no TCP listener."
    set_at = "boot"
}

ael.Flow("pair_a_device") {
    title = "Pair a device over TCP"
    statement = "How a client on another machine becomes a trusted device without a relay."
    mode = "pipeline"
    trigger = "The user runs `bot pair` on the server machine or picks Pair device in a connected client."
    steps = [
        ael.Step(ref.component("server").operation("manage_devices")) { action = "Create a one-time code and show it with the server's address, as text and as a QR code." }
        "On the other machine the user runs `bot host add` with the address and the code."
        ael.Step(ref.component("client").operation("connect")) { action = "Open TLS and send a proof computed from the code and the fingerprint of the certificate the client saw, never the code itself." }
        ael.Step(ref.component("server").operation("manage_devices")) { action = "Check the proof against its own certificate, so a server in the middle that presented another certificate fails, then issue a device token." }
        "The client saves the host entry, the pinned certificate and the token."
    ]
    satisfies = [ref.requirement("remote_attach")]
    preserves = [ref.invariant("remote_connections_are_authenticated_and_encrypted")]
}

# ---- Client -----------------------------------------------------------------

ael.State(ref.component("client"), "mirror") {
    title = "Client mirror"
    statement = "The client's copy of each subscribed read model with the log id and sequence it reflects, plus the ephemeral streams of what is on screen."
    form = "cache"
    persistence = "memory"
    access = "shared_read"
    concurrency = "single_owner"
    derived_from = ref.component("store").state("read_models")
    invalidation = "Replaced by a new snapshot when the server reports the cursor is too old, when a sequence gap is seen, or when the protocol version changes. Kept readable but marked stale while disconnected."
    consistency = "Eventually equal to the server's read model at the mirrored sequence."
    preserves = [ref.invariant("client_state_is_snapshot_plus_events")]
}

ael.State(ref.component("client"), "known_hosts") {
    title = "Known hosts"
    statement = "The servers this client can reach: for each, an ordered list of routes (local socket, bridge command, TCP address), the pinned certificate and the device token."
    form = "store"
    persistence = "disk"
    access = "owner_only"
    concurrency = "single_owner"
    preserves = [ref.invariant("secrets_are_owner_only_files")]
}

ael.Operation(ref.component("client"), "connect") {
    title = "Connect and stay connected"
    statement = "Opens the first usable route to a host, performs hello, resubscribes with the mirror's cursors, and reconnects with capped, jittered backoff when the stream drops or goes silent."
    interface = ref.interface("wire_protocol")
    reads = [ref.component("client").state("known_hosts")]
    writes = [ref.component("client").state("mirror")]
    effects = ["io"]
    post = [
        "A local host with no server running starts one in the background and waits for its socket, when auto-start is enabled. The started server is detached from the terminal, takes its environment from the user's login shell and not from the process that started it, and reads no `BOTD_*` variable it was not explicitly given. `bot bridge` follows the same rule."
        "Reconnecting never resends a command on its own. A command whose outcome is unknown is reported as such and can be retried with the same id."
        "The mirror's state and its cursor advance together, only after an event has been applied."
    ]
    errors = {
        CertificateChanged = "The server's certificate differs from the pinned one. The client refuses to send its token and tells the user to pair again."
        UpdateRequired = "Protocol versions do not overlap. The message says which side is older."
        AuthFailed = "The token was revoked. The client stops retrying until the user pairs again."
    }
    preserves = [
        ref.invariant("client_state_is_snapshot_plus_events")
        ref.invariant("remote_connections_are_authenticated_and_encrypted")
        ref.invariant("clients_see_only_the_wire")
    ]
}

ael.Config(ref.component("client"), "autostart") {
    title = "hosts.<name>.autostart"
    statement = "Whether a client that finds no server on a local host entry starts one in the background."
    set_at = "boot"
    values = ["true", "false"]
    default = "true"
}

# ---- Decisions --------------------------------------------------------------

ael.Decision("home_server_is_a_user_service") {
    title = "A home server runs as a user service"
    statement = "`botd service install` registers the server with launchd, as a systemd user unit, or as a Task Scheduler task for the user on Windows, so it starts at login or boot and is restarted if it exits. Auto-start by a client is the fallback for a machine where no service is installed."
    rationale = "Bots and scheduled tasks must keep running after a reboot with nobody logged in at a terminal. A server started as a side effect of some command also inherits that command's environment, which may be an agent's sandbox or an SSH session whose agent socket soon disappears."
    rejected_alternatives = {
        auto_start_only = "Nothing restarts the server after a reboot or a crash, and its environment depends on whoever happened to start it."
        system_wide_daemon = "Would run as root or a service account and lose the user's provider sign-ins and git credentials."
    }
    motivated_by = [ref.requirement("server_outlives_clients"), ref.requirement("long_lived_bots")]
    governs = [ref.component("server"), ref.component("cli")]
}

ael.Decision("one_protocol_over_any_byte_stream") {
    title = "One protocol over any byte stream"
    statement = "The protocol needs only an ordered, reliable byte stream. The server offers three: a Unix socket (a named pipe on Windows), the standard input and output of `bot bridge`, and TLS over TCP."
    rationale = "Every way of reaching another machine the user already has (SSH, Rex host commands, a tailnet, a LAN) can carry a byte stream. Making that the only requirement means botd adds no network machinery of its own for most of them."
    rejected_alternatives = {
        websocket_and_http = "Made for browsers. It adds an HTTP stack, ticket exchange for sockets that cannot set headers, and frame splitting, none of which a terminal client needs. A browser front end can later be served by a WebSocket listener that carries the same frames."
        grpc = "Needs code generation and an HTTP/2 stack, and cannot run over a plain pipe to `ssh`."
        binary_encoding = "MessagePack or similar would shrink frames, but transcripts are mostly text, and JSON frames can be read with standard tools and written by scripts. Revisit with a measurement if frame size becomes a limit."
    }
    motivated_by = [ref.requirement("remote_attach"), ref.requirement("multi_client_attach")]
    governs = [ref.interface("wire_protocol"), ref.component("protocol"), ref.component("server"), ref.component("client")]
}

ael.Decision("protocols_are_specifications") {
    title = "Protocols are published as specifications with conformance cases"
    statement = "Each protocol is documented in the shape of Ghostty's terminal API reference: an overview, concept pages (connection, frames, subscriptions, commands, roles), and one reference page per message with its syntax, the rules for each field, and numbered validation cases. A validation case is an exchange of frames and the result it must produce. The protocol crate's types generate a JSON Schema for every frame, and the validation cases run as a conformance suite against botd's own server and against any other server pointed at it."
    rationale = "A third-party server or front end can only be as correct as the specification it was written from. Generating the schema from the code keeps the reference from drifting, and runnable validation cases make conformance a test, not a claim."
    rejected_alternatives = {
        hand_written_reference_only = "Drifts from the code with the first change nobody remembered to document."
        client_libraries_instead_of_a_specification = "Ties every front end to the languages botd chooses to support, and gives another server nothing to test against."
        schema_without_behavior = "A JSON Schema says what a frame looks like, not what a server must do when it receives one."
    }
    motivated_by = [ref.requirement("open_protocol")]
    governs = [ref.component("protocol"), ref.interface("wire_protocol")]
}

ael.Decision("bridge_command_is_the_default_remote_route") {
    title = "A bridge command is the default remote route"
    statement = "A host entry may name a command whose standard input and output become the connection, by default `ssh <host> bot bridge`. The bridge connects to the remote machine's local socket and copies bytes. The same mechanism carries a Rex host command or any other tool that can run a remote process."
    rationale = "SSH already gives the user authentication, encryption and reachability to their home machine, and the remote server needs no open port. botd inherits all of it by writing no network code."
    rejected_alternatives = {
        tcp_pairing_only = "Forces the user to open a port and manage a second set of credentials when they already have SSH."
        ssh_port_forward_to_tcp = "It still needs a TCP listener and a token on the remote, and a tunnel process to manage."
        hosted_relay = "Ruled out by the no-relay decision."
    }
    motivated_by = [ref.requirement("remote_attach"), ref.invariant("no_unsolicited_egress")]
    governs = [ref.component("client"), ref.component("cli")]
}

ael.Decision("tcp_uses_pinned_tls_and_device_tokens") {
    title = "TCP uses pinned TLS and device tokens"
    statement = "For devices without a bridge, the server listens on TCP with a self-signed certificate. Pairing shows the certificate fingerprint with a one-time code, the client pins the certificate, and the code is exchanged for a long-lived device token with a role."
    rationale = "A phone or a machine without SSH access still needs a route. Pinning at pairing gives encryption and server authentication on a LAN without a certificate authority, and per-device tokens let the user revoke one lost device."
    rejected_alternatives = {
        plain_tcp_on_trusted_networks = "Sends tokens over plain HTTP on a LAN with a warning. One wrong network exposes full control of the user's agents."
        public_certificates = "Needs a domain name and an issuer, which a home machine on a LAN does not have."
        single_shared_password = "Cannot be revoked for one device and has no roles."
    }
    motivated_by = [ref.requirement("remote_attach"), ref.invariant("remote_connections_are_authenticated_and_encrypted")]
    governs = [ref.component("server"), ref.component("client")]
}

ael.Decision("two_roles") {
    title = "Two roles: operator and observer"
    statement = "A device is an operator, which can do everything, or an observer, which can read and subscribe but send no command that changes state."
    rationale = "The useful split is between a device its member drives and a display that only watches. What a member may do with each bot on a shared daemon is set in bot files, not in device roles."
    rejected_alternatives = {
        fine_grained_scopes = "More configuration than a single-user tool needs, and each scope is a table that must stay complete."
        no_roles = "A wall display or a shared screen would hold a token that can approve commands."
    }
    governs = [ref.component("server"), ref.interface("wire_protocol")]
}

ael.Decision("snapshot_then_sequenced_events") {
    title = "Snapshot, then sequenced events"
    statement = "Clients synchronize by subscription: a snapshot at a sequence number, then every later event in order, resumable from the last applied sequence."
    rationale = "The event log already orders everything by one sequence. Sending the same events the server folded, to a client that folds them with the same reducers, gives convergence with no merge logic."
    rejected_alternatives = {
        polling = "Wastes traffic and delays streaming output."
        send_whole_read_models_on_change = "Whole-row payloads make size a recurring performance problem that needs compact encodings and deduplication."
        client_side_merge = "There is one authority. Conflict-free replicated types solve a problem botd does not have."
    }
    motivated_by = [ref.requirement("multi_client_attach"), ref.invariant("client_state_is_snapshot_plus_events")]
    governs = [ref.interface("wire_protocol"), ref.component("client"), ref.component("server")]
}
