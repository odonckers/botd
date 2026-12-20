//! What can go wrong, and where it went wrong.

use std::fmt;
use std::io;
use std::path::PathBuf;

/// A position in a file, 1-based.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pos {
    pub path: PathBuf,
    pub line: usize,
    pub column: usize,
}

impl Pos {
    pub(crate) fn at(path: PathBuf, text: &str, offset: usize) -> Self {
        let before = &text[..offset.min(text.len())];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
        Self { path, line, column }
    }
}

impl fmt::Display for Pos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.path.display(), self.line, self.column)
    }
}

/// Where a value or a problem came from. The layers, in the order they apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    Default,
    ConfigFile(Pos),
    ProjectFile(Pos),
    /// A `[[folders]]` entry of `config.toml`.
    Folder(Pos),
    /// A `BOTD_*` environment variable, by name.
    Env(String),
    /// A `-c key=value` command-line flag, by its key: the value is left
    /// out, since it may be a secret. See [`Origin::flag`].
    Flag(String),
    /// A command-line argument, such as the value of `botd config set`.
    Argument,
}

impl Origin {
    /// The origin of a `-c` flag: its key. A flag with no `=` has no key and
    /// none of its text is kept, since it may be a mistyped secret.
    pub fn flag(text: &str) -> Self {
        let key = text.split_once('=').map_or("", |(key, _)| key);
        Self::Flag(key.to_owned())
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Default => f.write_str("default"),
            Self::ConfigFile(pos) | Self::ProjectFile(pos) | Self::Folder(pos) => pos.fmt(f),
            Self::Env(var) => write!(f, "${var}"),
            Self::Flag(key) if key.is_empty() => f.write_str("-c"),
            Self::Flag(key) => write!(f, "-c {key}"),
            Self::Argument => f.write_str("argument"),
        }
    }
}

/// One problem with one key or file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub origin: Origin,
    /// The dotted key, when the problem belongs to one.
    pub key: Option<String>,
    pub problem: Problem,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The text is not TOML.
    Syntax(String),
    /// The schema defines no such key. `suggestion` is the nearest valid key.
    UnknownKey { suggestion: Option<String> },
    /// A project file set a key that only `config.toml` may set.
    NotProjectScoped,
    /// The value has the wrong type or is outside its allowed set.
    Invalid(String),
    /// A required key is absent.
    Missing,
    /// Two keys disagree, or a key needs another that is absent.
    Conflict(String),
    /// The project file could not be read as text: a link, not a regular
    /// file, too large, not UTF-8, or an I/O error.
    Unreadable(String),
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.origin)?;
        let key = self
            .key
            .as_deref()
            .map_or_else(|| "a key".to_owned(), |k| format!("`{k}`"));
        match &self.problem {
            Problem::Syntax(message) => write!(f, "invalid TOML: {message}"),
            Problem::UnknownKey { suggestion } => {
                write!(f, "unknown key")?;
                if self.key.is_some() {
                    write!(f, " {key}")?;
                }
                match suggestion {
                    Some(s) => write!(f, "; did you mean `{s}`?"),
                    None => Ok(()),
                }
            }
            Problem::NotProjectScoped if matches!(self.origin, Origin::Folder(_)) => {
                write!(f, "{key} cannot be set in a `[[folders]]` entry")
            }
            Problem::NotProjectScoped => write!(
                f,
                "{key} cannot be set in a project file; the whole project file is ignored"
            ),
            Problem::Invalid(message) | Problem::Conflict(message) => match &self.key {
                Some(_) => write!(f, "{key}: {message}"),
                None => f.write_str(message),
            },
            Problem::Missing => write!(f, "{key} is required"),
            Problem::Unreadable(reason) => write!(
                f,
                "cannot read the file: {reason}; the whole project file is ignored"
            ),
        }
    }
}

/// The error every fallible operation of this crate returns.
#[derive(Debug)]
pub enum Error {
    /// `HOME` is unset or not absolute, so no XDG directory can be resolved.
    NoHome,
    Io {
        path: PathBuf,
        source: io::Error,
    },
    /// The configuration, or the value being written, does not match the schema.
    Invalid(Vec<Diagnostic>),
    /// A file was not the text an edit was worked out against, so nothing was
    /// written.
    Changed(PathBuf),
}

impl Error {
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(io::Error) -> Self {
        let path = path.into();
        move |source| Self::Io { path, source }
    }

    /// Whether the problem lies in what the user typed on the command line,
    /// an argument or a `-c` flag, rather than in a file or the environment.
    pub fn is_argument_error(&self) -> bool {
        matches!(self, Self::Invalid(ds)
            if ds.iter().all(|d| matches!(d.origin, Origin::Argument | Origin::Flag(_))))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoHome => f.write_str("HOME is unset or not an absolute path"),
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Changed(path) => write!(
                f,
                "{} changed while the edit was made, so nothing was written",
                path.display()
            ),
            Self::Invalid(diagnostics) => {
                for (i, d) in diagnostics.iter().enumerate() {
                    if i > 0 {
                        f.write_str("\n")?;
                    }
                    d.fmt(f)?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}
