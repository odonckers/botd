//! `bot config`.

use std::path::PathBuf;
use std::process::ExitCode;

use botd_config::{Dir, Error, FileKind, KeyNames, Location, Sources, XdgPaths, describe};
use clap::{Subcommand, ValueEnum};

use crate::exit;

#[derive(Subcommand)]
pub enum Command {
    /// Print a botd directory, or all five.
    Path { kind: Option<DirKind> },
    /// Print a key's effective value and the layer it came from.
    Get { key: String },
    /// Validate a value, then write it to config.toml in place.
    Set { key: String, value: String },
    /// Remove a key from config.toml, so its default applies.
    Unset { key: String },
    /// Validate the configuration, or one config, bot, profile or .botd.toml file.
    Check { file: Option<PathBuf> },
    /// Print the schema.
    Schema {
        #[arg(long, value_enum, default_value_t = Format::Json)]
        format: Format,
        /// The file whose schema to print, for JSON Schema.
        #[arg(long, value_enum, default_value_t = SchemaFile::Config)]
        file: SchemaFile,
    },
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
    Profile,
}

pub fn run(command: Command, flags: &[String]) -> ExitCode {
    match execute(command, flags) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(match &error {
                Error::Invalid(_) if error.is_argument_error() => exit::USAGE,
                Error::Invalid(_) => exit::INVALID_CONFIG,
                Error::NoHome | Error::Io { .. } => exit::FAILURE,
            })
        }
    }
}

fn execute(command: Command, flags: &[String]) -> Result<(), Error> {
    let paths = XdgPaths::from_env()?;
    match command {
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
            let effective = load(&paths, flags)?;
            for diagnostic in &effective.project_rejected {
                eprintln!("warning: {diagnostic}");
            }
            let setting = effective.get(&key).map_err(|d| Error::Invalid(vec![d]))?;
            println!("{setting}");
        }
        Command::Set { key, value } => {
            let file = paths.path(Location::ConfigFile);
            if botd_config::set(&file, &key, &value, waiting)? {
                eprintln!(
                    "{} was readable by other users; it is now readable only by you",
                    file.display()
                );
            }
        }
        Command::Unset { key } => {
            if !botd_config::unset(&paths.path(Location::ConfigFile), &key, waiting)? {
                eprintln!("{key} was not set");
            }
        }
        Command::Check { file: Some(file) } => {
            botd_config::check_file(&file)?;
            println!("{}: ok", file.display());
        }
        Command::Check { file: None } => {
            let effective = load(&paths, flags)?;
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
    Ok(())
}

fn waiting() {
    eprintln!("waiting for another bot config edit to finish");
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
        SchemaFile::Profile => FileKind::Profile,
    }
}
