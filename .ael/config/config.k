import ael
import ael.impl
import ael.ref

# ---------------------------------------------------------------------------
# Configuration and paths (R4 formats, R2 behavior).
# The per-key reference in docs/configuration.md is generated from the typed schema.
# This file fixes the layout, the layering and the rules every key obeys.
# ---------------------------------------------------------------------------

ael.Interface("xdg_layout") {
    title = "XDG directory layout"
    statement = "Where botd keeps files. Config: `$XDG_CONFIG_HOME/botd/` holds `config.toml`, `.config.toml.lock` (held while botd edits the file), `bots/*.toml`, `profiles/*.toml`, `workflows/*.toml`, `routines/*.toml` and `scripts/` (the user's scripts). Data: `$XDG_DATA_HOME/botd/` holds `postgres/` (the managed PostgreSQL cluster, empty or absent when `store.database` is a URL), `postgres.password` (the managed cluster's password, readable only by its owner and kept outside the cluster), `botd.db` (the SQLite log of botd before 0.2, imported once and kept), `backups/` (a folder for each `bot backup`), `server.lock` (beside the database it protects, so it cannot vanish while the server runs), `attachments/`, `worktrees/`, `asks/<session>/` (the folder of each ask that runs outside a project), `bots/<name>/` (each bot's home directory, where it keeps its own notes), `server/` (certificate and private key), `client/credentials.toml` (device tokens and pinned certificates), `client/memory-tokens.toml` (tokens for a memory server reached over TCP) State: `$XDG_STATE_HOME/botd/` holds `log/`, `processes.toml` (the ledger of harness processes the server started) and `tui.toml` (panel sizes). Cache: `$XDG_CACHE_HOME/botd/` holds harness probe results, and model catalogs. Runtime: `$XDG_RUNTIME_DIR/botd/` holds `server.sock` and `server.json`, falling back to `$XDG_STATE_HOME/botd/run/` when the variable is unset. botd-mem, the default memory server, keeps its files under its own `botd-mem` folders, which botd never reads, and botd finds its socket at `$XDG_RUNTIME_DIR/botd-mem/memory.sock`, or `$XDG_STATE_HOME/botd-mem/run/memory.sock` when that variable is unset."
    mechanism = "format"
    compatibility = "A path is never moved without a migration that runs on first start of the new version. Deleting the cache directory loses nothing. Deleting the state directory loses only logs and UI layout."
    preserves = [ref.invariant("files_live_only_in_xdg_dirs")]
}

ael.Interface("config_file") {
    title = "Configuration file"
    statement = "`config.toml`, with one table per area: `[server]` (listeners, device defaults, keep-awake), `[store]`, `[threads]` (default model, permission mode, where new threads run, queueing, compaction), `[worktrees]`, `[git]` (fetch, branch naming, commit and pull-request text), `[profiles.<profile>]`, `[hosts.<name>]` (routes to servers), `[tui]` (layout, mouse, Rex), `[tools]` (external tools), `[tasks]` (archiving), `[keys]` (key bindings by context), `[notifications]` (how a front end shows a notification), `[notify]` (where the server sends notifications when no front end is in use), `[schedule]`, `[webhooks]` (listener and hooks), `[bots]` (the default bot, the hop limit between bots), `[ask]` (how `bot ask` starts a session), `[memory]` and `[[folders]]` (settings by folder). Bots, profiles (presets for worker threads), workflows and routines are one TOML file each in their directories. A bot file's `[access]` table declares its manager, whom it may reach, and which of its steps wait for approval. Scheduled tasks are data that users and agents create at run time, so they live in the event store; `[schedule]` only configures the scheduler. A project may carry `.botd.toml` at its root for project-scoped keys: scripts, worktree setup, and overrides of the keys in `[threads]`, `[worktrees]` and `[git]` that the schema marks project-scoped. A `[[folders]]` entry names a folder and sets project-scoped keys for every project under it, such as the default model, which names a profile and so its own sign-in. The permission mode is never project-scoped. A key marked secret holds a file path or the name of an environment variable, never the secret itself."
    mechanism = "format"
    compatibility = "Keys are only added within a major version. A renamed or removed key keeps loading for one major version with a deprecation warning that names its replacement. Every key has a default, so an empty file is valid."
    preserves = [ref.invariant("unknown_config_is_an_error"), ref.invariant("one_schema_describes_all_config")]
}

ael.Invariant("files_live_only_in_xdg_dirs") {
    title = "Files live only in XDG directories"
    statement = "botd writes only under its XDG directories, inside a project's git repository (refs under `refs/botd/` and the metadata git keeps for worktrees it was asked to create), and where a harness itself writes. One exception: when the user has made `config.toml` a symbolic link, an edit writes through to the link's target, and creates no directory outside the XDG directories. All paths come from one resolver. The XDG defaults are used on macOS too."
    rationale = "The user asked for a standard layout. A stray dotfile in the home directory or a file under `~/Library` breaks the promise that five directories hold everything."
    category = "consistency"
    scope = [ref.component("config"), ref.interface("xdg_layout")]
}

ael.Invariant("unknown_config_is_an_error") {
    title = "Unknown or invalid config is an error"
    statement = "A key the schema does not define, or a value of the wrong type or outside its allowed set, is reported with its file, line and the nearest valid key. A server refuses to start on an invalid file. A running server that sees an invalid edit keeps its last valid configuration and reports the error to clients."
    rationale = "A silently ignored typo in a permission-mode key leaves agents running with more access than the user believes they set."
    category = "safety"
    scope = [ref.component("config"), ref.interface("config_file")]
}

ael.Invariant("one_schema_describes_all_config") {
    title = "One schema describes all config"
    statement = "Every key, its type, default, allowed values, whether it applies at boot or live, whether a project file may set it, and its description are declared once in the typed schema. Validation, `bot config` output, the settings screen and the docs reference are all derived from that declaration."
    rationale = "A key that exists in code but not in the reference is undiscoverable, and a reference written by hand drifts from the code."
    category = "consistency"
    scope = [ref.component("config"), ref.component("docs_site")]
}

ael.Invariant("project_commands_need_approval") {
    title = "Project-supplied commands need approval"
    statement = "A command that comes from a project's `.botd.toml` (a script or a worktree setup step) runs only after the user approved that exact command text for that project on that server. A changed command needs a new approval. An approval is an event in the log, not a setting. A command waiting for approval is an item in the decision queue. No project file can raise the permission mode of the threads that run in it."
    rationale = "A project file arrives with a clone or a pull. Running its commands unseen, or letting it grant its own agents full access, would let any repository execute code as the user."
    category = "security"
    scope = [ref.component("config"), ref.component("engine")]
}

ael.Invariant("untrusted_projects_load_no_agent_config") {
    title = "Untrusted projects load no agent configuration"
    statement = "A harness session loads a project's own agent configuration (Claude Code's project settings, their hooks and `.mcp.json` servers) only after the user trusted that project on that server. Trust is an event in the log, given by answering a decision or with `bot project trust`, and taken back the same way. Opening the first session in an untrusted project that has such configuration raises a decision in the queue; the session does not wait for it and runs without that configuration."
    rationale = "A harness run headless shows no trust prompt and runs a repository's hooks and MCP servers at once. A cloned repository must not run code as the user before the user has looked at it."
    category = "security"
    scope = [ref.component("config"), ref.component("engine"), ref.component("harness_claude")]
}

ael.Invariant("config_holds_no_secrets") {
    title = "Config holds no secrets"
    statement = "The schema marks every key that names a credential. Such a key holds a file path or an environment variable name, the secret is read only by the process that needs it, and its value never appears in `bot config` output, in logs or on the wire. A free-form environment table such as `profiles.<profile>.env` can hold whatever the user writes there, so the schema marks its values secret as well: botd shows the variable names and redacts every value in `bot config` output, in logs and on the wire."
    rationale = "The config file is meant to be read, versioned in dotfiles and shown in a settings screen, including to observer devices."
    category = "security"
    scope = [ref.component("config"), ref.interface("config_file")]
}

ael.State(ref.component("config"), "effective_config") {
    title = "Effective configuration"
    statement = "The merged, validated configuration a process runs with, and for each value the layer it came from."
    form = "model"
    persistence = "memory"
    access = "shared_read"
    concurrency = "immutable"
    consistency = "Replaced as a whole on reload. Readers hold one consistent version."
}

ael.Operation(ref.component("config"), "load") {
    title = "Load and reload"
    statement = "Resolves paths, reads the layers in order (built-in defaults, `config.toml`, the `[[folders]]` entries whose folder holds the project from the widest to the narrowest, the project file for project-scoped keys, `BOTD_*` environment variables, command-line flags), validates the result and publishes it. The server reloads when the file changes, and reads the layers again for a project's root when a client asks for the defaults of a new thread there."
    interface = ref.interface("config_file")
    writes = [ref.component("config").state("effective_config")]
    effects = ["io"]
    post = [
        "A later layer overrides an earlier one key by key."
        "A reload applies keys marked live at once and reports keys marked boot as pending a restart."
    ]
    errors = {
        Invalid = "The file does not parse or does not match the schema. The message carries file, line, key and the nearest valid key."
        ProjectKeyNotAllowed = "A project file set a key that is not project-scoped. The key is rejected and the rest of the project file is ignored."
    }
    preserves = [
        ref.invariant("unknown_config_is_an_error")
        ref.invariant("files_live_only_in_xdg_dirs")
        ref.invariant("config_holds_no_secrets")
    ]
}

ael.Operation(ref.component("config"), "edit") {
    title = "Edit a key"
    statement = "Sets or unsets one key in `config.toml`, keeping the file's comments, ordering and formatting, after validating the new value."
    interface = ref.interface("config_file")
    effects = ["io"]
    post = [
        "The file is replaced atomically, so a crash leaves the old or the new file, never a partial one."
        "An invalid value changes nothing."
    ]
    preserves = [ref.invariant("unknown_config_is_an_error")]
}

ael.Operation(ref.component("config"), "describe") {
    title = "Describe the schema"
    statement = "Emits the schema as JSON Schema and as a reference document, and prints the effective value and source layer of any key."
    post = ["The docs site's configuration page is this output. A build fails when the committed page differs from it."]
    preserves = [ref.invariant("one_schema_describes_all_config")]
}

ael.Decision("xdg_on_every_platform") {
    title = "XDG directories on every platform"
    statement = "botd uses the XDG base directories and their defaults (`~/.config`, `~/.local/share`, `~/.local/state`, `~/.cache`) on Linux and macOS alike."
    rationale = "The user keeps dotfiles under `~/.config` on a Mac and wants one layout to document, back up and sync across machines."
    rejected_alternatives = {
        macos_library_directories = "Splits the layout by platform and hides config where terminal users do not look."
        single_dot_directory = "`~/.botd` mixes config a user edits with data, logs and sockets, so it cannot be versioned or cleaned selectively."
    }
    motivated_by = [ref.requirement("xdg_config_and_storage")]
    governs = [ref.interface("xdg_layout"), ref.component("config")]
}

ael.Decision("server_config_is_the_servers_file") {
    title = "Each machine's file configures that machine"
    statement = "A server reads its own `config.toml`. A client reads its own for `[hosts]`, `[tui]`, `[keys]` and `[notifications]`. A client changes a remote server's settings only by asking that server to edit its file."
    rationale = "With the server on a home machine and the client elsewhere, there are two files. Saying which machine owns which table removes any question of whose value wins."
    rejected_alternatives = {
        client_pushes_its_config_to_the_server = "Two clients with different files would fight over server behavior."
        per_device_settings_stored_on_the_server = "It makes the server a settings database for user interfaces it knows nothing about."
    }
    motivated_by = [ref.decision("config_file_is_the_source")]
    governs = [ref.component("config"), ref.interface("config_file")]
}

# ---- Bindings ---------------------------------------------------------------

impl.Bind(ref.interface("xdg_layout")) {
    code = [impl.symbol("XdgPaths", file = "crates/botd-config/src/paths.rs")]
}

impl.Bind(ref.interface("config_file")) {
    code = [impl.symbol("CONFIG", file = "crates/botd-config/src/schema.rs")]
}

impl.Bind(ref.component("config").state("effective_config")) {
    code = [
        impl.symbol("Effective", file = "crates/botd-config/src/effective.rs")
        impl.symbol("LiveConfig", file = "crates/botd-config/src/effective.rs")
    ]
}

impl.Bind(ref.component("config").operation("load")) {
    code = [
        impl.symbol("load", file = "crates/botd-config/src/load.rs")
        impl.symbol("LiveConfig::reload", file = "crates/botd-config/src/effective.rs")
    ]
    verified_by = [impl.file("crates/botd-config/tests/secrets.rs", purpose = "A property test writes arbitrary values into `profiles.<profile>.env` through the file, `bot config set`, `-c` and `BOTD_*`, valid and invalid, and checks that no `get`, `settings()`, `check`, error, `Debug` or `Display` output of the config crate contains one, nor a rejected value of `env_files` or `inherit_env`. It also checks that the schema, the JSON Schema and the docs page mark the values secret. `SecretString` yields its text only through `expose_secret`, shown by `compile_fail` doctests in `value.rs`. Logs, the wire and which process reads a secret belong to the server and the harness adapters and are not covered here.")]
}

impl.Bind(ref.component("config").operation("edit")) {
    code = [
        impl.symbol("apply", file = "crates/botd-config/src/edit.rs")
        impl.symbol("replace_text", file = "crates/botd-config/src/edit.rs")
        impl.symbol("write_atomic", file = "crates/botd-config/src/edit.rs")
    ]
}

impl.Bind(ref.component("config").operation("describe")) {
    code = [
        impl.symbol("json_schema", file = "crates/botd-config/src/describe.rs")
        impl.symbol("fill_reference", file = "crates/botd-config/src/describe.rs")
    ]
    verified_by = [impl.symbol("configuration_page_matches_the_schema", file = "crates/botd-config/tests/docs.rs")]
}

impl.Bind(ref.component("config").operation("write_chief")) {
    code = [
        impl.symbol("write_chief", file = "crates/botd-config/src/bots.rs", purpose = "Writes chief's file and soul into a directory of its own and renames it to bots/, only when bots/ does not exist.")
        impl.symbol("write_chief", file = "crates/botd-server/src/bots.rs", purpose = "Calls write_chief at server start, before the bot files are loaded, and reports a failure without stopping the server.")
    ]
    verified_by = [
        impl.symbol("a_start_with_no_bots_directory_writes_chief_and_its_soul", file = "crates/botd-config/tests/bots.rs", purpose = "With no bots directory, chief's file and soul are written; with one present, nothing is.")
        impl.symbol("the_docs_show_the_files_chief_is_written_with", file = "crates/botd-config/tests/bots.rs", purpose = "The configuration and souls docs show the exact file and soul botd writes. The file has no [access] table: the schema does not know it yet.")
    ]
}

impl.Bind(ref.invariant("chief_is_written_once")) {
    verified_by = [
        impl.symbol("chief_is_never_written_again_whatever_the_user_did", file = "crates/botd-config/tests/bots.rs", purpose = "After an edit, a rename and a deletion of chief's files, a later start writes nothing while bots/ exists.")
        impl.symbol("the_first_start_writes_chief_and_a_restart_keeps_its_standing_thread", file = "crates/botd-server/tests/wire.rs", purpose = "A server writes chief at its first start, and a restart leaves the user's edit to the soul alone.")
    ]
}
