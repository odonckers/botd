//! The schema: every key of every file, declared once.
//!
//! Each `table!` block declares a Rust struct and, from the same lines, the
//! [`KeyDef`] list that validation, `bot config`, the JSON Schema and the docs
//! page read. [`CONFIG`], [`PROJECT`], [`BOT`] and [`PRESET`] arrange the
//! tables into the shape of each file.

use toml_edit::Value;

use crate::policy::AgentPolicy::{self, Free, Held, Never};
#[allow(clippy::wildcard_imports)]
use crate::value::*;
use botd_domain::NotifiedEvent;

/// The keys that can run commands, open the network, name a credential or
/// reach another server.
const OUTSIDE: AgentPolicy =
    Held("it can run commands, open the network, name a credential or reach another server");
/// The keys that set a permission mode.
const MODE: AgentPolicy = Held("it changes a permission mode");
/// The keys that say which tools an agent may use.
const TOOLS: AgentPolicy = Held("it changes which tools an agent may use");
/// The keys of a bot's `[access]` table.
const ACCESS: AgentPolicy = Held("it changes a bot's `[access]` table");
/// The keys that hold for every bot at once.
const EVERY_BOT: &str = "it holds for every bot at once";

/// When a changed value takes effect in a running process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applies {
    /// At the next start.
    Boot,
    /// At once.
    Live,
}

/// Which files may set a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Only this machine's `config.toml`, the environment and flags.
    Machine,
    /// Also a project's `.botd.toml`.
    Project,
}

/// A key's default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultValue {
    /// A TOML value.
    Toml(&'static str),
    /// No fixed value; the text says what applies instead.
    Described(&'static str),
    /// The key must be set.
    Required,
}

/// One key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyDef {
    pub name: &'static str,
    pub kind: Kind,
    pub default: DefaultValue,
    pub applies: Applies,
    pub scope: Scope,
    /// The key names a credential. It holds a file path or a variable name,
    /// never the credential itself, so its values are shown. A key whose
    /// values must be redacted says so in its kind instead: see
    /// [`Kind::holds_secrets`].
    pub names_credential: bool,
    /// What an agent may do with the key. Every key says, so a key added
    /// later cannot be changed by an agent until someone has decided how.
    pub agent: AgentPolicy,
    pub doc: &'static str,
}

impl KeyDef {
    /// The description on one line.
    pub fn description(&self) -> String {
        self.doc.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

pub(crate) type BuildError = (&'static str, String);

/// Looks up a table's values by key, for `build`.
pub(crate) type Lookup<'f, 'v> = &'f dyn Fn(&str) -> Option<&'v Value>;

fn parse_default<T: ConfigValue>(toml: &str) -> Result<T, String> {
    let value: Value = toml
        .parse()
        .map_err(|e| format!("bad default `{toml}`: {e}"))?;
    T::parse(&value)
}

/// Declares a table: a struct whose fields are its keys, plus `KEYS`.
///
/// Each key is
/// `name: Type = default, Boot|Live, Machine|Project, agent[, credential];`
/// with its doc comment as the key's description. `agent` is what an agent
/// may do with the key: `Free`, `Held(why)` or `Never(why)`, as in
/// [`AgentPolicy`]. The default is a TOML
/// literal, `(? "text")` for a described default (the field is an `Option`),
/// or `(!)` for a required key.
macro_rules! table {
    (@ty $ty:ty, (? $d:literal)) => { Option<$ty> };
    (@ty $ty:ty, $d:tt) => { $ty };
    (@default (? $d:literal)) => { DefaultValue::Described($d) };
    (@default (!)) => { DefaultValue::Required };
    (@default $d:literal) => { DefaultValue::Toml($d) };
    (@credential) => { false };
    (@credential credential) => { true };
    (@build $get:ident, $key:expr, $ty:ty, (? $d:literal)) => {
        $get($key).map(<$ty as ConfigValue>::parse).transpose().map_err(|e| ($key, e))
    };
    (@build $get:ident, $key:expr, $ty:ty, (!)) => {
        match $get($key) {
            Some(v) => <$ty as ConfigValue>::parse(v).map_err(|e| ($key, e)),
            None => Err(($key, "is required".to_owned())),
        }
    };
    (@build $get:ident, $key:expr, $ty:ty, $d:literal) => {
        match $get($key) {
            Some(v) => <$ty as ConfigValue>::parse(v),
            None => parse_default::<$ty>($d),
        }
        .map_err(|e| ($key, e))
    };
    (
        $(#[doc = $tdoc:literal])*
        $name:ident {
            $(
                $(#[doc = $doc:literal])+
                $field:ident: $ty:ty = $default:tt, $applies:ident, $scope:ident, $agent:expr $(, $credential:ident)?;
            )*
        }
    ) => {
        $(#[doc = $tdoc])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name {
            $($(#[doc = $doc])+ pub $field: table!(@ty $ty, $default),)*
        }

        impl $name {
            pub const KEYS: &'static [KeyDef] = &[$(KeyDef {
                name: stringify!($field),
                kind: <$ty as ConfigValue>::KIND,
                default: table!(@default $default),
                applies: Applies::$applies,
                scope: Scope::$scope,
                names_credential: table!(@credential $($credential)?),
                agent: $agent,
                doc: concat!($($doc),+),
            }),*];

            pub(crate) fn build(get: Lookup<'_, '_>) -> Result<Self, BuildError> {
                Ok(Self { $($field: table!(@build get, stringify!($field), $ty, $default)?,)* })
            }
        }
    };
}

table! {
    /// `[server]`. Read by the server.
    Server {
        /// TCP addresses to listen on with TLS, in addition to the local socket, such as
        /// `"0.0.0.0:7443"` or a tailnet address. Empty means no TCP listener. A device pairs
        /// with `bot pair` before it can connect.
        listen: Vec<HostPort> = "[]", Boot, Machine, OUTSIDE;
        /// The daemon's name, the part after the `@` in every address on this daemon, such as
        /// `home-mac` in `chief@home-mac`, and the name clients show for this server. Empty
        /// means the machine's host name, cut at its first `.`. Either way the name is tidied the
        /// same way: lowercased, any character other than a letter, digit or `-` made `-`, `-`
        /// trimmed from both ends and at most 64 characters kept, so a name that is not tidy
        /// still starts the server.
        /// Changing it changes the address of every person and bot on the daemon.
        name: String = r#""""#, Boot, Machine, OUTSIDE;
        /// The role a newly paired device gets: `operator` (can do everything) or `observer`
        /// (can read, cannot change anything). `bot pair --role` overrides it.
        default_device_role: DeviceRole = r#""operator""#, Live, Machine, OUTSIDE;
        /// Keep the machine from sleeping while any turn is running.
        keep_awake: bool = "true", Live, Machine, OUTSIDE;
        /// How often the server checks each harness's install and sign-in state.
        profile_probe_interval: Duration<10, DAY> = r#""5m""#, Live, Machine, OUTSIDE;
        /// `error`, `warn`, `info`, `debug` or `trace`.
        log_level: LogLevel = r#""info""#, Live, Machine, OUTSIDE;
        /// Log files older than this are deleted.
        log_retention: Duration<HOUR, { 3650 * DAY }> = r#""14d""#, Live, Machine, OUTSIDE;
    }
}

table! {
    /// `[store]`. Read by the server.
    Store {
        /// `managed` runs botd's own PostgreSQL in `$XDG_DATA_HOME/botd/postgres/`, on a Unix
        /// socket only. A `postgres://user@host/database` URL uses your own server instead. It
        /// names the user, and holds no password: that comes from the `PGPASSWORD` environment
        /// variable, or from the password file `PGPASSFILE` names (`~/.pgpass` when unset).
        /// Only `sslmode`, `connect_timeout` and `application_name` may follow a `?`.
        database: StoreDatabase = r#""managed""#, Boot, Machine, OUTSIDE;
        /// The directory with `initdb`, `postgres` and `pg_ctl` for the managed database, which
        /// must be PostgreSQL 16 or newer. Empty means botd looks on `PATH`, where `pg_config
        /// --bindir` points, in `/usr/lib/postgresql/*/bin` and in Homebrew's `postgresql@*/bin`,
        /// and uses the first that has all three, the newest version first. `bot backup` and
        /// `bot restore` also use `pg_dump` and `pg_restore` from that directory, and with a URL
        /// for `store.database` they look there for the ones of the server's version or newer.
        postgres_bin: MaybePath = r#""""#, Boot, Machine, OUTSIDE;
        /// `full` flushes each commit to disk before it is acknowledged, so an accepted task
        /// survives a power cut: `synchronous_commit = on`. `normal` is `synchronous_commit =
        /// off`, which is faster and can lose the last moments of work on a power cut.
        durability: Durability = r#""full""#, Boot, Machine, OUTSIDE;
        /// The largest step body the activity log keeps in its row. A larger body, such as a long
        /// tool output, is stored as an attachment file by content hash and the row links it.
        /// Bodies are redacted before this applies, so a secret is in neither place.
        inline_limit: Size<0, GIB> = r#""64KiB""#, Live, Machine, OUTSIDE;
    }
}

table! {
    /// `[threads]`. Read by the server. Applies to new threads.
    Threads {
        /// `profile/model`, such as `mistral/mistral-medium-latest`. Empty means the first enabled
        /// profile and its own default model: profiles on the botd harness first, then `acp`,
        /// `pi`, `claude` and `codex`, each harness's profiles by name.
        default_model: ModelRef = r#""""#, Live, Project, Held("it changes the model every new thread runs on");
        /// Model options by id, such as `effort = "high"`. Each harness lists its options in the
        /// model picker. An option the model lacks is ignored.
        default_model_options: ModelOptions = "{}", Live, Project, Held("it changes the options of the model every new thread runs on");
        /// `approval_required`, `auto_accept_edits`, `auto` or `full_access`. A mode the harness
        /// lacks is shown as unavailable and never emulated. The default asks before every command,
        /// and the botd harness, Claude Code and most ACP agents have it. The botd harness has
        /// no `auto`, which is the harness's own judgement of what to ask.
        permission_mode: PermissionMode = r#""auto_accept_edits""#, Live, Machine, Never(EVERY_BOT);
        /// Steps that wait for your approval in every thread of every bot, on top of the bot's own
        /// `ask_before`: `message_bot`, `hand_off_task`, `start_worker`, `start_session`, `read_session`,
        /// `message_session`, `stop_session`, `create_bot` and `configure`.
        ask_before: Vec<AskStep> = "[]", Live, Machine, Never(EVERY_BOT);
        /// Where a new thread runs: `project` (the project folder) or `worktree` (a new git
        /// worktree and branch).
        run_in: RunIn = r#""project""#, Live, Project, Held("it changes where new threads run");
        /// A message sent while a turn runs: `steer` sends it into the running turn, `queue`
        /// holds it for the next turn. When the harness declines a steer, the message is queued.
        follow_up: FollowUp = r#""steer""#, Live, Project, Free;
        /// When to compact a long idle thread: `on_return` (when you send the next message),
        /// `before_cache_expires`, or `off`.
        idle_compaction: IdleCompaction = r#""on_return""#, Live, Machine, Free;
    }
}

table! {
    /// `[worktrees]`. Read by the server.
    Worktrees {
        /// Branch a new worktree from the remote's copy of the base branch instead of the local one.
        start_from_origin: bool = "true", Live, Project, Free;
        /// Submodules to check out in a new worktree: `recursive`, `top_level` or `none`.
        submodules: Submodules = r#""recursive""#, Live, Project, Free;
        /// Remove a thread's worktree and branch when you delete the thread.
        remove_on_thread_delete: bool = "false", Live, Project, Held("it removes worktrees and branches");
        /// Remove a worktree this long after its thread was last active. Empty means never. A
        /// worktree with uncommitted changes is never removed automatically.
        remove_after: MaybeDuration<HOUR, { 3650 * DAY }> = r#""""#, Live, Project, Held("it removes worktrees and branches");
    }
}

table! {
    /// `[git]`. Read by the server.
    Git {
        /// How often to fetch each open project's remote in the background. Empty turns
        /// background fetch off.
        fetch_interval: MaybeDuration<30, { 7 * DAY }> = r#""5m""#, Live, Machine, Free;
        /// How worktree branches are named: `static` (prefix and a short id) or `generated` (a
        /// model names it from the first message).
        branch_naming: BranchNaming = r#""static""#, Live, Project, Free;
        /// Prefix for new branches, followed by `/`.
        branch_prefix: String = r#""botd""#, Live, Project, Free;
        /// Extra instructions for `generated` branch names.
        branch_instructions: String = r#""""#, Live, Project, Held("it is what a model is told when it writes text for your repository");
        /// `profile/model` used to write commit messages, pull request text and generated branch
        /// names. Empty means the thread's own model.
        writer_model: ModelRef = r#""""#, Live, Project, Held("it changes which model writes text for your repository");
        /// `repo_conventions` (follow the repository's history), `conventional_commits`, or `custom`.
        commit_style: CommitStyle = r#""repo_conventions""#, Live, Project, Free;
        /// Instructions for commit and pull request text. Required when `commit_style` is `custom`.
        commit_instructions: String = r#""""#, Live, Project, Held("it is what a model is told when it writes text for your repository");
        /// Fill in the repository's pull request template when it has one.
        follow_pr_template: bool = "true", Live, Project, Free;
    }
}

table! {
    /// `[profiles.<profile>]`. Read by the server. One setup of one harness, with its own sign-in
    /// and settings.
    ProfileTable {
        /// The harness the profile runs: `claude` (Claude Code), `codex`, `pi`, `acp` (any Agent
        /// Client Protocol agent) or `botd` (botd's own agent loop, botd-loop, which needs a `provider`). Required for
        /// any profile not named `claude`, `codex`, `pi` or `mistral`.
        harness: HarnessKind = (? "the profile name"), Boot, Machine, OUTSIDE;
        /// Turn the profile off without deleting its table. Threads on a disabled profile stay
        /// readable.
        enabled: bool = "true", Live, Machine, OUTSIDE;
        /// Label in the model picker. Empty means the profile name.
        display_name: String = r#""""#, Live, Machine, OUTSIDE;
        /// The harness's executable, as a path or a name looked up on `PATH`. The botd harness
        /// runs none.
        binary: String = (? r#"`"claude"`, `"codex"`, `"pi"` or `"vibe-acp"`"#), Live, Machine, OUTSIDE;
        /// The harness's own config directory, passed as `CLAUDE_CONFIG_DIR`, `CODEX_HOME`,
        /// `PI_CODING_AGENT_DIR` or `VIBE_HOME`: an absolute path or one under `~/`. Empty means the harness's default. Set
        /// it to give a profile its own sign-in. An `acp` agent botd does not know has no such
        /// variable, so `home` is refused for it.
        home: MaybePath = r#""""#, Live, Machine, OUTSIDE;
        /// Extra arguments for the harness, one array item per argument. Only the `acp` harness
        /// passes them, to start the agent in its ACP mode, as in `args = ["acp"]`.
        args: Vec<String> = "[]", Live, Machine, OUTSIDE;
        /// Environment variables to set.
        env: std::collections::BTreeMap<String, SecretString> = "{}", Live, Machine, OUTSIDE;
        /// Names of variables to pass through from the server's own environment. Nothing else is
        /// passed except the basics (`PATH`, `HOME`, `USER`, `SHELL`, `LANG`, `TERM`, `TMPDIR`) and
        /// the proxy and certificate variables (`HTTPS_PROXY`, `HTTP_PROXY`, `NO_PROXY`, in either
        /// case, `SSL_CERT_FILE` and `NODE_EXTRA_CA_CERTS`).
        inherit_env: Vec<EnvName> = "[]", Live, Machine, OUTSIDE, credential;
        /// Variables whose value is read from a file, such as an API key. Never a Claude plan's
        /// token: a plan signs in through `claude` itself, and `CLAUDE_CODE_OAUTH_TOKEN` and the
        /// CLI's other plan-token variables are refused here, in `env` and in `inherit_env`.
        /// The file must be yours, and no other user may read or write it: the profile is not
        /// started otherwise.
        env_files: std::collections::BTreeMap<String, CredentialPath> = "{}", Live, Machine, OUTSIDE, credential;
        /// The provider a `botd` profile sends its model calls to: the name of a
        /// `[providers.<provider>]` table. Required for the botd harness, and refused for any
        /// other, whose harness reaches its own models.
        provider: NameRef = r#""""#, Boot, Machine, OUTSIDE;
        /// A script that gives a `botd` profile's `web` tools a search: it gets the query as its
        /// one argument and prints the results. Empty means the profile has `fetch` and no
        /// `search`. An absolute path or one under `~/`.
        search: MaybePath = r#""""#, Boot, Machine, OUTSIDE;
        /// Hosts a `botd` profile's `fetch` may reach although they are on this machine or its
        /// network: names or addresses, with no scheme or port, as in
        /// `["docs.internal", "10.0.0.7"]`. `fetch` refuses loopback, private, shared
        /// (`100.64.0.0/10`), link-local, unspecified and multicast addresses, so a page the model
        /// reads cannot send it to a service on this machine. The host of the provider's
        /// `base_url` is always allowed. Behind a proxy (`HTTPS_PROXY`), the proxy resolves names,
        /// and botd can check only addresses written in the URL.
        fetch_allow: Vec<String> = "[]", Boot, Machine, OUTSIDE;
        /// Model ids to leave out of the model picker.
        hidden_models: Vec<String> = "[]", Live, Machine, OUTSIDE;
        /// Close a session's process after this long with no turn running. The thread resumes in
        /// a new process on the next message.
        idle_timeout: Duration<10, { 7 * DAY }> = r#""5m""#, Live, Machine, OUTSIDE;
        /// How many sessions the profile runs at once, from 1 to 64. A turn that needs a new
        /// session while the profile is at the cap closes its longest-idle session first; when
        /// every session is running a turn, it waits until one closes. A plan's limits assume
        /// ordinary, individual use, and the cap keeps an always-on server within it.
        max_sessions: MaxSessions = "5", Live, Machine, OUTSIDE;
    }
}

table! {
    /// `[providers.<provider>]`. Read by the server. One inference provider and your API key for
    /// it, which the botd harness sends its model calls to: Mistral, Fireworks AI, a model
    /// server on your own network, or any other.
    ProviderTable {
        /// The provider's wire format: `mistral` (Mistral's chat completions) or `openai` (any
        /// OpenAI-compatible server, such as Fireworks AI, Ollama, LM Studio or vLLM). Required for any
        /// provider not named `mistral` or `openai`.
        api: Api = (? "the provider name"), Boot, Machine, OUTSIDE;
        /// Where requests go, such as `http://127.0.0.1:11434/v1`. The key goes only there.
        base_url: HttpUrl = (? r#"`"https://api.mistral.ai/v1"` for `mistral` and `"https://api.openai.com/v1"` for `openai`"#), Boot, Machine, OUTSIDE;
        /// A file that holds the API key: an absolute path or one under `~/`. Leave it out for a
        /// server that needs no key, such as one on this machine. The file must be yours, and no
        /// other user may read or write it: the profiles that use the provider are not started
        /// otherwise.
        key_file: CredentialPath = (? "no key"), Boot, Machine, OUTSIDE, credential;
        /// The model a thread runs on when it names none, such as `mistral-small-latest`: the
        /// model behind `profile/default`. Empty means a thread must name its model.
        model: String = r#""""#, Boot, Machine, OUTSIDE;
    }
}

table! {
    /// `[hosts.<name>]`. Read by the client. A server this client can reach.
    Host {
        /// Routes to try in order. The first that connects is used. See the route keys below.
        routes: Routes = (? r#"`[{ kind = "socket" }]` for `local`, else required"#), Boot, Machine, OUTSIDE;
        /// Connect to this host when none is named. At most one host may set it.
        default: bool = "false", Boot, Machine, OUTSIDE;
        /// When a `socket` route finds no server running, start one in the background and wait
        /// for it. Has no effect on other routes.
        autostart: bool = "true", Boot, Machine, OUTSIDE;
    }
}

table! {
    /// `[tui]`. Read by the client.
    Tui {
        /// Rex integration: `auto` uses Rex when `REX_BLOCK` is set.
        /// `off` never uses it.
        rex: Rex = r#""auto""#, Boot, Machine, Free;
        /// Capture mouse clicks and scrolling. Turn it off to let the terminal select text.
        mouse: bool = "true", Live, Machine, Free;
        /// The lines drawn around the conversation, the composer and the task pane: `rounded`,
        /// `plain`, `thick`, `double`, or `none` for no lines at all.
        border: Border = r#""rounded""#, Live, Machine, Free;
        /// How the panes sit together: `boxed` draws a box around each pane, `relaxed` adds a
        /// space around each box, and `compact` draws only one line between panes.
        panes: Panes = r#""boxed""#, Live, Machine, Free;
        /// `wide` (panels side by side), `narrow` (one panel at a time with a tab bar), or `auto`.
        layout: Layout = r#""auto""#, Live, Machine, Free;
        /// With `layout = "auto"`, use the narrow layout when the terminal is narrower than this
        /// many columns.
        narrow_below: u16 = "100", Live, Machine, Free;
        /// Tool calls in the transcript: `show_all`, `hide_successful` or `hide_all`.
        tool_calls: ToolCalls = r#""show_all""#, Live, Machine, Free;
        /// `unified` or `split` (old and new side by side, in the wide layout only).
        diff_layout: DiffLayout = r#""unified""#, Live, Machine, Free;
        /// Hide changes that only touch whitespace.
        diff_ignore_whitespace: bool = "false", Live, Machine, Free;
        /// Wrap long lines in the transcript. Off, long lines scroll sideways.
        word_wrap: bool = "true", Live, Machine, Free;
        /// `24h` or `12h`.
        time_format: TimeFormat = r#""24h""#, Live, Machine, Free;
        /// Order threads within a project by `updated` or `created`.
        thread_sort: ThreadSort = r#""updated""#, Live, Machine, Free;
        /// Ask before deleting a thread, reverting a checkpoint or cancelling a task.
        confirm_destructive: bool = "true", Live, Machine, Held("it turns off the question before something is deleted, reverted or cancelled");
    }
}

/// `keys.<context>.<action>`. Read by the client. A leaf of a map, not a
/// table, so it is declared directly.
pub const BINDING: KeyDef = KeyDef {
    name: "<action>",
    kind: <KeyBinding as ConfigValue>::KIND,
    default: DefaultValue::Described("the action's default keys"),
    applies: Applies::Live,
    scope: Scope::Machine,
    names_credential: false,
    agent: Held("a binding can hide or remap the keys you rely on"),
    doc: "The keys bound to an action in a context. An empty array unbinds the action.",
};

table! {
    /// `[tools]`. Read by the client. The command line the TUI runs for each kind of tool, in the
    /// folder of the thread on screen: in a split beside it under Rex, and elsewhere in the whole
    /// terminal until the tool exits. `{file}` is a file you pick from the ones the thread
    /// changed, or any path you type, and `{base}` the revision its changes start from. A tool that is not set has no action. The
    /// editor is `$VISUAL` or `$EDITOR`.
    Tools {
        /// A diff viewer for the thread's changes, such as `git diff {base} | ydiff -s`.
        diff: String = (? "not set"), Live, Machine, OUTSIDE;
        /// A Git client, such as `lazygit`. Offered only in a Git repository.
        git: String = (? "not set"), Live, Machine, OUTSIDE;
        /// A Markdown reader, such as `leaf --watch {file}`.
        markdown: String = (? "not set"), Live, Machine, OUTSIDE;
        /// A file manager, such as `yazi`.
        files: String = (? "not set"), Live, Machine, OUTSIDE;
        /// A terminal browser for a link in the thread, such as `carbonyl {url}`.
        browser: String = (? "not set"), Live, Machine, OUTSIDE;
    }
}

table! {
    /// `[notifications]`. Read by the client.
    Notifications {
        /// What to notify about: `decision` (something waits on you), `task_finished`,
        /// `task_failed`, `turn_finished`, `turn_failed`.
        events: Vec<NotifiedEvent> = r#"["decision", "task_finished", "task_failed"]"#, Live, Machine, OUTSIDE;
        /// Ring the terminal bell.
        bell: bool = "true", Live, Machine, OUTSIDE;
        /// Show an operating system notification, through `osascript` on macOS or `notify-send`
        /// on Linux.
        desktop: bool = "false", Live, Machine, OUTSIDE;
        /// Do not notify about the thread that is on screen.
        skip_when_visible: bool = "true", Live, Machine, OUTSIDE;
    }
}

table! {
    /// `[notify]`. Read by the server.
    Notify {
        /// What to notify about, as in `[notifications]`: `decision`, `task_finished`,
        /// `task_failed`, `turn_finished`, `turn_failed`.
        events: Vec<NotifiedEvent> = r#"["decision", "task_finished", "task_failed"]"#, Live, Machine, OUTSIDE;
        /// How long a focused front end may go without input before it counts as idle.
        idle_after: Duration<1, DAY> = r#""5m""#, Live, Machine, OUTSIDE;
        /// Where to send what waits on you when no front end is in use, tried in order until one
        /// succeeds. See the notifier keys below.
        notifiers: Notifiers = r#"[{ kind = "system" }]"#, Live, Machine, OUTSIDE;
    }
}

table! {
    /// `[schedule]`. Read by the server.
    Schedule {
        /// Off, no scheduled task fires. Tasks are kept.
        enabled: bool = "true", Live, Machine, Held("it turns every scheduled task on or off");
        /// A fire time missed while the server was down: `run_once` runs it once after start,
        /// `skip` waits for the next.
        missed: MissedFire = r#""run_once""#, Live, Machine, Free;
        /// IANA time zone for daily times, such as `Europe/Amsterdam`. Empty means the server
        /// machine's time zone.
        timezone: String = r#""""#, Live, Machine, Free;
    }
}

table! {
    /// `[bots]`. Read by the server.
    Bots {
        /// The bot that plain `bot`, `bot run` and `bot capture` use when none is named.
        /// `chief` is the bot botd writes on first start. Empty means each command must
        /// name one. The name is checked against `bots/` when it is used, not when the
        /// file loads.
        default: NameRef = r#""chief""#, Live, Machine, Held("it changes which bot answers when you name none");
        /// How many steps from one bot to another one action may cause: a message, a handed-off
        /// task or an escalation counts one, and what the bot that receives it does in turn counts
        /// the next. A step past the limit is refused and raised to you. `0` lets no bot reach
        /// another.
        max_hops: MaxHops = "6", Live, Machine, Never(EVERY_BOT);
    }
}

table! {
    /// `[ask]`. Read by the client. How `bot ask` starts a session.
    Ask {
        /// After the first reply: `once` prints it and exits, `continue` waits in the terminal for
        /// another question, `tui` opens the session in the TUI.
        mode: AskMode = r#""once""#, Live, Machine, Free;
        /// Where an ask runs: `scratch` (a folder of its own under botd's data directory) or
        /// `here` (the project around the current directory, as `bot new` finds it).
        run_in: AskIn = r#""scratch""#, Live, Machine, Held("it changes where your next `bot ask` runs");
        /// A preset whose model, options, instructions, permission mode and tools an ask uses
        /// instead of the keys below. Empty means the keys below.
        preset: NameRef = r#""""#, Live, Machine, Held("it changes which preset your next `bot ask` runs with");
        /// `profile/model`.
        model: ModelRef = (? "`threads.default_model`"), Live, Machine, Held("it changes the model your next `bot ask` runs on");
        /// Model options by id.
        model_options: ModelOptions = (? "`threads.default_model_options`"), Live, Machine, Held("it changes the model your next `bot ask` runs on");
        /// The kinds of tool an ask may use, as in a preset. `bot ask --here` adds `read`.
        tools: Vec<ToolClass> = r#"["web"]"#, Live, Machine, TOOLS;
        /// Given to the agent ahead of the first question.
        instructions: String = r#""Answer briefly, in plain text that reads well in a terminal.""#, Live, Machine, Held("it is what an agent is told when you ask");
    }
}

table! {
    /// `[memory]`. Read by the server.
    Memory {
        /// Where the memory server is: `botmemd` (its socket in this machine's runtime
        /// directory), the path of a Unix socket, or an `http://` or `https://` URL. `off`
        /// turns memory off. Over TCP the address must be HTTPS unless it is loopback. Tokens
        /// for a server over TCP are not config: `bot memory login <bot>` stores them in
        /// `client/memory-tokens.toml`.
        server: MemoryServer = r#""botmemd""#, Boot, Machine, OUTSIDE;
    }
}

table! {
    /// `[botmemd]`. Read by botmemd at start. How it fills a priming; see the botmemd page.
    Botmemd {
        /// Percent of weight each fresh citation adds to a match in the cued layer. `0` ranks
        /// by text alone.
        citation_weight: Percent = "50", Boot, Machine, Held("it changes what every bot remembers and reads");
        /// How long until a citation counts half.
        citation_half_life: Duration<DAY, { 3650 * DAY }> = r#""30d""#, Boot, Machine, Held("it changes what every bot remembers and reads");
        /// How far back the recent layer reaches for the bot's episodes.
        recent_window: Duration<HOUR, { 3650 * DAY }> = r#""14d""#, Boot, Machine, Held("it changes what every bot remembers and reads");
        /// How soon an intent must fall due to stand in the recent layer.
        due_window: Duration<HOUR, { 3650 * DAY }> = r#""7d""#, Boot, Machine, Held("it changes what every bot remembers and reads");
        /// How many characters of the event the cued layer searches with.
        search_chars: u16 = "1000", Boot, Machine, Held("it changes what every bot remembers and reads");
    }
}

table! {
    /// A bot file, `bots/<name>.toml`.
    BotFile {
        /// The bot's stable id, which keeps its standing thread and its history when the file is
        /// renamed. Without it the id comes from the file name. No two files may have one id.
        id: Uuid = (? "derived from the name"), Live, Machine, Never("the id makes a bot the bot it is, with its history and memory");
        /// Shown beside the bot in the TUI and in `bot run --help`.
        description: String = r#""""#, Live, Machine, Free;
        /// Standing instructions, given to the agent ahead of everything else in its thread.
        instructions: String = (!), Live, Machine, Free;
        /// `profile/model`.
        model: ModelRef = (? "`threads.default_model`"), Live, Machine, Free;
        /// Model options by id.
        model_options: ModelOptions = (? "`threads.default_model_options`"), Live, Machine, Free;
        /// The bot's own permission mode. Worker threads it starts take theirs from
        /// their preset or `[threads]`.
        permission_mode: PermissionMode = (? "`threads.permission_mode`"), Live, Machine, MODE;
        /// The bot's soul file, relative to `$XDG_CONFIG_HOME/botd/`, and under it: no absolute
        /// path and no `..`. Empty means no soul. A file named here that does not exist is an
        /// error that names it.
        soul: String = (? "`bots/<name>.soul.md`"), Live, Machine, Held("it names the file the bot's soul is read from");
    }
}

table! {
    /// `[access]` in a bot file: what the bot may do beyond its own tasks.
    Access {
        /// The bot this one reports to. Empty means it reports to you. A loop, or a name with no
        /// bot file, makes the file unusable and names the bots involved.
        reports_to: ReportsTo = r#""""#, Live, Machine, ACCESS;
        /// Bots it may message on its own: names, and the groups `manager`, `reports`, `team`,
        /// `peers` and `all`. A bot may always answer a message it received.
        talk_to: Vec<Target> = "[]", Live, Machine, ACCESS;
        /// Bots it may hand tasks to, named as in `talk_to`. The outcome comes back to it, and its
        /// own task waits for it. Empty by default: a bot hands a task to no bot until its file
        /// says so.
        delegate_to: Vec<Target> = "[]", Live, Machine, ACCESS;
        /// Whether it may take a question or blocker to the bot it reports to, and so message
        /// that bot about a task they share. A bot that reports to you escalates as a decision in
        /// your queue.
        escalate: bool = "true", Live, Machine, ACCESS;
        /// Whose steps in `bot log` it may read: `none`, `reports` or `team`. A bot that oversees
        /// a bot may also message it about a task they share.
        oversee: Oversee = r#""none""#, Live, Machine, ACCESS;
        /// What it may do with plain sessions through `bot`: `none`, `start` (open them with
        /// `bot new`, in a project it names, and read, message and stop the ones it opened) or
        /// `manage` (also list the newest plain sessions with `bot sessions`, and read, message
        /// and stop any plain session). A session it opens runs in no wider a permission mode
        /// than its own, and a bot has at most 3 open at once. A message into a session that
        /// runs wider than the bot, in permission mode or tools, waits for your yes.
        sessions: Sessions = r#""none""#, Live, Machine, ACCESS;
        /// `no`, `ask` (you see the whole file in the decision queue before it is written) or
        /// `yes`. A new bot reports to its maker or below and never has more access than its maker.
        create_bots: CreateBots = r#""no""#, Live, Machine, ACCESS;
        /// What it may change through `bot`: `self` (its own file and soul), `settings` (`config.toml`
        /// and the presets), bot names, and the groups `manager`, `reports`, `team`, `peers` and
        /// `all`. A change to any `[access]` table, `ask_before` list or permission mode always waits
        /// for your yes, and a bot never gives any bot more access than it has.
        configure: Vec<ConfigureTarget> = "[]", Live, Machine, ACCESS;
        /// What happens when it changes a soul it may configure: `ask` (the diff waits for your
        /// yes), `tell` (written at once, and the diff is in `bot log`) or `locked` (only you can
        /// change it). The setting of the bot whose soul changes decides.
        soul: SoulPolicy = r#""ask""#, Live, Machine, ACCESS;
        /// Steps that wait for your approval: `message_bot` (which also holds an escalation to a
        /// bot), `hand_off_task`, `start_worker`, `start_session`, `read_session`, `message_session`,
        /// `stop_session`, `create_bot` and `configure`.
        ask_before: Vec<AskStep> = "[]", Live, Machine, ACCESS;
    }
}

impl Access {
    /// What a bot with no `[access]` table may do: nothing beyond its own tasks.
    ///
    /// # Panics
    ///
    /// Never: every key of the table has a default, which a test checks.
    pub fn none() -> Self {
        Self::build(&|_| None).expect("every key of the access table has a default")
    }
}

table! {
    /// A preset file, `presets/<name>.toml`.
    PresetFile {
        /// Shown in the preset picker and to bots choosing a preset.
        description: String = r#""""#, Live, Machine, Free;
        /// Given to the agent ahead of the prompt.
        instructions: String = (!), Live, Machine, Held("it is what an agent is told when a session starts from the preset");
        /// Steps that wait for your approval in every thread a bot starts from the preset, on
        /// top of its bot's own `ask_before` and `[threads] ask_before`, and the steps the
        /// thread that started it holds. The list is read when the thread starts, so a change
        /// applies to threads started afterwards.
        ask_before: Vec<AskStep> = "[]", Live, Machine, Held("it changes which steps wait for your yes in a thread started from the preset");
        /// `profile/model`.
        model: ModelRef = (? "`threads.default_model`"), Live, Machine, Held("it changes the model a session from the preset runs on, and `bot ask` uses the preset you name in `ask.preset`");
        /// Model options by id.
        model_options: ModelOptions = (? "`threads.default_model_options`"), Live, Machine, Held("it changes the options of the model a session from the preset runs on");
        /// As in `[threads]`.
        permission_mode: PermissionMode = (? "`threads.permission_mode`"), Live, Machine, MODE;
        /// Start in plan mode, where the agent proposes a plan before it edits. Needs a harness
        /// with plan mode.
        plan: bool = "false", Live, Machine, Held("it changes whether a session from the preset plans before it edits");
        /// `project` or `worktree`.
        run_in: RunIn = (? "`threads.run_in`"), Live, Machine, Held("it changes where a session from the preset runs");
        /// The kinds of tool the agent may use: `web` (search and fetch pages), `read` (read
        /// files), `edit` (change files) and `shell` (run commands). botd never emulates a
        /// limit: a thread whose harness cannot hold the agent to this list does not start.
        tools: Vec<ToolClass> = r#"["read", "edit", "shell", "web"]"#, Live, Machine, TOOLS;
    }
}

table! {
    /// `[scripts.<name>]` in `.botd.toml`.
    Script {
        /// A shell command, run with `sh -c` in the thread's folder (the project or its
        /// worktree). `<name>` is lowercase letters, digits and `-`.
        command: String = (!), Live, Project, OUTSIDE;
        /// Shown in the command palette.
        description: String = r#""""#, Live, Project, Free;
    }
}

table! {
    /// `[worktree]` in `.botd.toml`.
    WorktreeSetup {
        /// Commands run in order in each new worktree, before the agent starts.
        setup: Vec<String> = "[]", Live, Project, OUTSIDE;
        /// Hold the thread's first turn until setup finishes. Off, the agent starts while setup runs.
        wait_for_setup: bool = "true", Live, Project, Free;
        /// Commands run in a worktree just before botd removes it.
        teardown: Vec<String> = "[]", Live, Project, OUTSIDE;
    }
}

/// What a map table's names may contain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameRule {
    /// ASCII letters, digits, `-` and `_`.
    Ident,
    /// Lowercase ASCII letters, digits and `-`. See [`Name`].
    Name,
    /// Any non-empty string.
    Any,
}

impl NameRule {
    pub(crate) fn check(self, s: &str) -> Result<(), String> {
        let ok = match self {
            Self::Ident => {
                !s.is_empty()
                    && s.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            }
            Self::Name => Name::new(s).is_ok(),
            Self::Any => !s.is_empty(),
        };
        if ok {
            Ok(())
        } else {
            Err(format!("`{s}` is not a valid name here"))
        }
    }
}

/// The shape of a file, or of a table in it.
#[derive(Debug, Clone, Copy)]
pub enum Node {
    Table {
        keys: &'static [KeyDef],
        tables: &'static [(&'static str, Node)],
        /// Another table whose children are also valid here.
        extends: Option<&'static Node>,
    },
    /// A table of user-named entries, each shaped like `of`.
    Map {
        placeholder: &'static str,
        names: NameRule,
        of: &'static Node,
    },
    Leaf(&'static KeyDef),
}

const fn keys(keys: &'static [KeyDef]) -> Node {
    Node::Table {
        keys,
        tables: &[],
        extends: None,
    }
}

/// `config.toml`.
pub const CONFIG: Node = Node::Table {
    keys: &[],
    tables: &[
        ("server", keys(Server::KEYS)),
        ("store", keys(Store::KEYS)),
        ("threads", keys(Threads::KEYS)),
        ("worktrees", keys(Worktrees::KEYS)),
        ("git", keys(Git::KEYS)),
        (
            "profiles",
            Node::Map {
                placeholder: "<profile>",
                names: NameRule::Ident,
                of: &keys(ProfileTable::KEYS),
            },
        ),
        (
            "providers",
            Node::Map {
                placeholder: "<provider>",
                names: NameRule::Ident,
                of: &keys(ProviderTable::KEYS),
            },
        ),
        (
            "hosts",
            Node::Map {
                placeholder: "<name>",
                names: NameRule::Ident,
                of: &keys(Host::KEYS),
            },
        ),
        ("tui", keys(Tui::KEYS)),
        (
            "keys",
            Node::Map {
                placeholder: "<context>",
                names: NameRule::Ident,
                of: &Node::Map {
                    placeholder: "<action>",
                    names: NameRule::Any,
                    of: &Node::Leaf(&BINDING),
                },
            },
        ),
        ("tools", keys(Tools::KEYS)),
        ("notifications", keys(Notifications::KEYS)),
        ("notify", keys(Notify::KEYS)),
        ("schedule", keys(Schedule::KEYS)),
        ("bots", keys(Bots::KEYS)),
        ("ask", keys(Ask::KEYS)),
        ("memory", keys(Memory::KEYS)),
        ("botmemd", keys(Botmemd::KEYS)),
    ],
    extends: None,
};

/// A project's `.botd.toml`: its own tables, plus every `config.toml` key,
/// of which only the project-scoped ones are allowed.
pub const PROJECT: Node = Node::Table {
    keys: &[],
    tables: &[
        (
            "scripts",
            Node::Map {
                placeholder: "<name>",
                names: NameRule::Name,
                of: &keys(Script::KEYS),
            },
        ),
        ("worktree", keys(WorktreeSetup::KEYS)),
    ],
    extends: Some(&CONFIG),
};

/// The path of a `[[folders]]` entry.
const FOLDER_PATH: KeyDef = KeyDef {
    name: "path",
    kind: Kind::Str(StrRule::Any),
    default: DefaultValue::Required,
    applies: Applies::Live,
    scope: Scope::Project,
    names_credential: false,
    agent: Held("it chooses which projects the entry's keys apply to"),
    doc: "The folder: an absolute path, or one starting with `~/`. The entry applies to every project under it.",
};

/// One `[[folders]]` entry of `config.toml`: a folder, and the project-scoped
/// keys of every `config.toml` table that apply to the projects under it.
/// Unlike a project file it has no scripts and no worktree setup.
pub(crate) const FOLDER: Node = Node::Table {
    keys: &[FOLDER_PATH],
    tables: &[],
    extends: Some(&CONFIG),
};

/// `bots/<name>.toml`.
pub const BOT: Node = Node::Table {
    keys: BotFile::KEYS,
    tables: &[("access", keys(Access::KEYS))],
    extends: None,
};

/// `presets/<name>.toml`.
pub const PRESET: Node = keys(PresetFile::KEYS);

/// A child of a node, found by name.
pub(crate) enum Child {
    Leaf(&'static KeyDef),
    Node(&'static Node),
}

impl Node {
    /// The child named `name`, for a table node.
    pub(crate) fn child(&'static self, name: &str) -> Option<Child> {
        match self {
            Self::Table {
                keys,
                tables,
                extends,
            } => keys
                .iter()
                .find(|k| k.name == name)
                .map(Child::Leaf)
                .or_else(|| {
                    tables
                        .iter()
                        .find(|(n, _)| *n == name)
                        .map(|(_, node)| Child::Node(node))
                })
                .or_else(|| extends.and_then(|e| e.child(name))),
            Self::Map { .. } | Self::Leaf(_) => None,
        }
    }

    /// Every child name of a table node, for suggestions.
    pub(crate) fn child_names(&self) -> Vec<&'static str> {
        match self {
            Self::Table {
                keys,
                tables,
                extends,
            } => {
                let mut names: Vec<_> = keys
                    .iter()
                    .map(|k| k.name)
                    .chain(tables.iter().map(|(n, _)| *n))
                    .collect();
                if let Some(e) = extends {
                    names.extend(e.child_names());
                }
                names
            }
            Self::Map { .. } | Self::Leaf(_) => Vec::new(),
        }
    }

    /// Every key under this node, with its dotted path. Map entries are shown
    /// by their placeholder, such as `profiles.<profile>.binary`.
    pub fn keys(&'static self) -> Vec<(String, &'static KeyDef)> {
        let mut out = Vec::new();
        self.collect("", &mut out);
        out
    }

    fn collect(&'static self, prefix: &str, out: &mut Vec<(String, &'static KeyDef)>) {
        let join = |name: &str| {
            if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}.{name}")
            }
        };
        match self {
            Self::Table {
                keys,
                tables,
                extends,
            } => {
                if let Some(e) = extends {
                    e.collect(prefix, out);
                }
                out.extend(keys.iter().map(|k| (join(k.name), k)));
                for (name, node) in *tables {
                    node.collect(&join(name), out);
                }
            }
            Self::Map {
                placeholder, of, ..
            } => of.collect(&join(placeholder), out),
            Self::Leaf(def) => out.push((prefix.to_owned(), def)),
        }
    }
}
