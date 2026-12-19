//! `bot config`.

use std::path::PathBuf;
use std::process::ExitCode;

use botd_client::domain::{BotName, ConfigChange, ConfigFile};
use botd_config::{Dir, Error, FileKind, KeyNames, Location, Sources, XdgPaths, describe};
use clap::{Args, Subcommand, ValueEnum};

use crate::exit;

#[derive(Subcommand)]
pub enum Command {
    /// Print a botd directory, or all five.
    Path {
        /// The one directory to print. With none, all five.
        kind: Option<DirKind>,
    },
    /// Print a key's effective value and the layer it came from.
    Get {
        /// The key, as `table.key`, such as `threads.permission_mode`.
        key: String,
    },
    /// Validate a value, then write it to config.toml, or to a bot or preset
    /// file, in place.
    Set {
        #[command(flatten)]
        file: FileArg,
        /// The key, as `table.key`, such as `threads.permission_mode`.
        key: String,
        /// The value. A table is set whole, as a TOML inline table.
        value: String,
    },
    /// Remove a key from config.toml, or from a bot or preset file, so its
    /// default applies.
    Unset {
        #[command(flatten)]
        file: FileArg,
        /// The key, as `table.key`, such as `threads.permission_mode`.
        key: String,
    },
    /// Validate the configuration, or one config, bot, preset or .botd.toml file.
    Check {
        /// The file to check. With none, the whole configuration.
        file: Option<PathBuf>,
    },
    /// Print the schema.
    Schema {
        /// How to print the schema.
        #[arg(long, value_enum, default_value_t = Format::Json)]
        format: Format,
        /// The file whose schema to print, for JSON Schema.
        #[arg(long, value_enum, default_value_t = SchemaFile::Config)]
        file: SchemaFile,
    },
}

/// The file a key is in. With neither option it is `config.toml`.
#[derive(Args)]
pub struct FileArg {
    /// Change this bot's file, `bots/<name>.toml`, such as `instructions` or
    /// `access.talk_to`.
    #[arg(long, value_name = "NAME", conflicts_with = "preset")]
    bot: Option<BotName>,
    /// Change this preset's file, `presets/<name>.toml`.
    #[arg(long, value_name = "NAME")]
    preset: Option<String>,
}

impl FileArg {
    fn file(self) -> ConfigFile {
        match (self.bot, self.preset) {
            (Some(name), _) => ConfigFile::Bot { name },
            (None, Some(name)) => ConfigFile::Preset { name },
            (None, None) => ConfigFile::Settings,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub enum DirKind {
    Config,
    Data,
    State,
    Cache,
    Runtime,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Format {
    /// JSON Schema, for editor completion.
    Json,
    /// The reference tables of the docs page.
    Markdown,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum SchemaFile {
    Config,
    Project,
    Bot,
    Preset,
}

pub fn run(command: Command, flags: &[String]) -> ExitCode {
    // A change goes to the server when one runs, so that it is held to the
    // access of whoever asks and is recorded, and to the files when none does.
    let paths = match XdgPaths::from_env() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(exit::FAILURE);
        }
    };
    match execute(&paths, command, flags) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(exit_for(&error))
        }
    }
}

/// The exit code that says what kind of failure `error` is.
pub(crate) fn exit_for(error: &Error) -> u8 {
    match error {
        Error::Invalid(_) if error.is_argument_error() => exit::USAGE,
        Error::Invalid(_) => exit::INVALID_CONFIG,
        Error::NoHome | Error::Io { .. } | Error::Changed(_) => exit::FAILURE,
    }
}

fn execute(paths: &XdgPaths, command: Command, flags: &[String]) -> Result<ExitCode, Error> {
    match command {
        Command::Set { file, key, value } => {
            let change = ConfigChange::Set {
                file: file.file(),
                key,
                value,
            };
            return Ok(crate::configure::make(paths, &change));
        }
        Command::Unset { file, key } => {
            let change = ConfigChange::Unset {
                file: file.file(),
                key,
            };
            return Ok(crate::configure::make(paths, &change));
        }
        Command::Path { kind: Some(kind) } => println!("{}", paths.dir(dir(kind)).display()),
        Command::Path { kind: None } => {
            for kind in DirKind::value_variants() {
                let name = kind
                    .to_possible_value()
                    .map(|v| v.get_name().to_owned())
                    .unwrap_or_default();
                println!("{name:<8}{}", paths.dir(dir(*kind)).display());
            }
        }
        Command::Get { key } => {
            let effective = load(paths, flags)?;
            for diagnostic in &effective.project_rejected {
                eprintln!("warning: {diagnostic}");
            }
            let setting = effective.get(&key).map_err(|d| Error::Invalid(vec![d]))?;
            println!("{setting}");
        }
        Command::Check { file: Some(file) } => {
            botd_config::check_file(&file)?;
            println!("{}: ok", file.display());
        }
        Command::Check { file: None } => {
            let effective = load(paths, flags)?;
            if !effective.project_rejected.is_empty() {
                return Err(Error::Invalid(effective.project_rejected));
            }
            println!("{}: ok", paths.path(Location::ConfigFile).display());
        }
        Command::Schema {
            format: Format::Json,
            file,
        } => print!("{}", describe::json_schema(file_kind(file))),
        Command::Schema {
            format: Format::Markdown,
            ..
        } => {
            for (id, table) in describe::reference_tables() {
                println!("## {id}\n\n{table}\n");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Loads every layer, with the project found from the working directory.
pub fn load(paths: &XdgPaths, flags: &[String]) -> Result<botd_config::Effective, Error> {
    let cwd = std::env::current_dir().ok();
    let project_root = cwd.as_deref().and_then(botd_config::project_root);
    let env: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect();
    botd_config::load(&Sources {
        paths,
        project_root: project_root.as_deref(),
        env: &env,
        flags,
        key_names: key_names(),
    })
}

/// The TUI's action table, against which `[keys]` names are checked. The TUI
/// has no action table yet, so every name is accepted until it does.
fn key_names() -> Option<KeyNames<'static>> {
    None
}

fn dir(kind: DirKind) -> Dir {
    match kind {
        DirKind::Config => Dir::Config,
        DirKind::Data => Dir::Data,
        DirKind::State => Dir::State,
        DirKind::Cache => Dir::Cache,
        DirKind::Runtime => Dir::Runtime,
    }
}

fn file_kind(file: SchemaFile) -> FileKind {
    match file {
        SchemaFile::Config => FileKind::Config,
        SchemaFile::Project => FileKind::Project,
        SchemaFile::Bot => FileKind::Bot,
        SchemaFile::Preset => FileKind::Preset,
    }
}
