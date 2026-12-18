//! XDG path resolution and the typed configuration schema.
//!
//! [`paths`] resolves every file botd uses. [`schema`] declares every key once;
//! [`load`](load()) validates and layers the files into an [`Effective`]
//! configuration; [`set`] and [`unset`] edit `config.toml` in place; and
//! [`describe`] renders the schema as JSON Schema and as the docs page's tables.

pub mod bots;
mod build;
pub mod careful;
mod database_url;
pub mod describe;
pub mod diff;
mod edit;
mod effective;
mod error;
mod load;
pub mod paths;
pub mod read;
mod render;
pub mod schema;
pub mod value;

pub use build::{
    BotDocument, Config, HostEntry, ProjectSettings, ProviderInstance, check_file, check_text,
};
pub use edit::{Applied, Change, apply, preview, read_file_text, replace_text, set, unset};
pub use effective::{Effective, LiveConfig, Setting, Shown};
pub use error::{Diagnostic, Error, Origin, Pos, Problem};
pub use load::{FileKind, KeyNames, Sources, load, project_root};
pub use paths::{Dir, Location, XdgPaths};
pub use read::MAX_FILE_BYTES;
