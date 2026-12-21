//! XDG path resolution and the typed configuration schema.
//!
//! [`paths`] resolves every file botd uses. [`schema`] declares every key once;
//! [`load`](load()) validates and layers the files into an [`Effective`]
//! configuration; [`apply`] edits a file in place; and
//! [`describe`] renders the schema as JSON Schema and as the docs page's tables.

pub mod bots;
mod build;
mod database_url;
pub mod describe;
pub mod diff;
mod edit;
mod effective;
mod error;
mod key;
mod load;
pub mod paths;
pub mod policy;
pub mod read;
mod render;
pub mod schema;
mod secrets;
pub mod value;

pub use build::{BotDocument, Config, HostEntry, Profile, ProjectSettings, check_file, check_text};
pub use edit::{Applied, BotPresentation, Change, apply, preview, read_file_text, replace_text};
pub use effective::{Effective, LiveConfig, Setting, Shown};
pub use error::{Diagnostic, Error, Origin, Pos, Problem};
pub use key::ResolvedKey;
pub use load::{FileKind, Sources, load, project_root};
pub use paths::{Dir, Location, XdgPaths, preset_file_in};
pub use policy::AgentPolicy;
pub use read::MAX_FILE_BYTES;
pub use render::quote_string;
