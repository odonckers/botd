//! `apply`: edit one key of a config, bot or preset file in place.
//!
//! An existing value is replaced by splicing its bytes, and a removed key
//! takes only its own lines, so every other byte of the file stays as it was.
//! Where a splice cannot be made (a key in an inline table, a new key) the
//! edit goes through `toml_edit`, which also keeps unrelated formatting.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use toml_edit::{Document, DocumentMut, Item, Table, TableLike, Value};

use crate::build::check_text;
use crate::diff;
use crate::effective::canonical;
use crate::error::{Diagnostic, Error, Origin, Problem};
use crate::key::ResolvedKey;
use crate::load::{FileKind, KeyPath, dotted};
use crate::read::{Links, read_text};

fn argument_error(key: &str, problem: Problem) -> Error {
    Error::Invalid(vec![Diagnostic {
        origin: Origin::Argument,
        key: Some(key.to_owned()),
        problem,
    }])
}

/// One edit of one key of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Writes `value`, read as the key's type: a string as typed (or a quoted
    /// TOML string), an array as TOML or comma-separated items, anything
    /// else as TOML.
    Set { key: String, value: String },
    /// Removes the key, so its default applies.
    Unset { key: String },
}

impl Change {
    /// The key the edit is of.
    pub fn key(&self) -> &str {
        match self {
            Self::Set { key, .. } | Self::Unset { key } => key,
        }
    }
}

/// What an edit did to a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    /// The file's text before the edit, empty when there was no file.
    pub before: String,
    /// The text after it. Equal to `before` when the edit changed nothing.
    pub after: String,
    /// What the edit did, as lines that start with a space, `-` or `+`, safe
    /// to show or to log: no secret of the file is in it.
    pub diff: String,
    /// The key the edit is of, as the schema has it.
    pub key: ResolvedKey,
    /// For [`Change::Unset`], whether the file held the key.
    pub removed: bool,
    /// Whether the file was restricted to its owner, because it holds a secret.
    pub restricted: bool,
}

/// An edit, checked against the schema of the kind of file it is for.
struct Checked {
    key: ResolvedKey,
    /// The value to write, `None` to remove the key.
    value: Option<Value>,
}

impl Checked {
    fn new(kind: FileKind, change: &Change) -> Result<Self, Error> {
        let text = change.key();
        let key = ResolvedKey::new(kind, text)?;
        let value = match change {
            Change::Set { value, .. } => {
                let value = key
                    .def()
                    .kind
                    .parse_text(value)
                    .map_err(|e| argument_error(text, Problem::Invalid(e)))?;
                let value: Value = canonical(&value).parse().map_err(|_| {
                    argument_error(text, Problem::Invalid("cannot be written".into()))
                })?;
                Some(value)
            }
            Change::Unset { .. } => None,
        };
        Ok(Self { key, value })
    }

    /// The text after the edit, and whether an unset removed the key.
    fn run(&self, text: &str) -> Result<(String, bool), Error> {
        let Some(value) = &self.value else {
            return Ok(self.remove(text));
        };
        let edited = match splice_set(text, self.key.segments(), value) {
            Some(edited) => edited,
            None => with_document(text, |doc| insert(doc, self.key.segments(), value.clone()))?,
        };
        Ok((edited, false))
    }

    fn remove(&self, text: &str) -> (String, bool) {
        if let Some(edited) = splice_unset(text, self.key.segments()) {
            return (edited, true);
        }
        let mut removed = false;
        let edited = with_document(text, |doc| {
            let segments = self.key.segments();
            let (parent, last) = segments.split_at(segments.len() - 1);
            removed = navigate(doc.as_table_mut(), parent)
                .and_then(|t| t.remove(&last[0]))
                .is_some();
            Ok(())
        });
        // A text that does not parse has no key to remove.
        edited.map_or_else(|_| (text.to_owned(), false), |edited| (edited, removed))
    }
}

/// Makes `change` to the file of `kind` at `path`, and says what it did.
///
/// The file is rewritten only when the whole result is valid. With
/// `expected`, the file must read as that text when the lock is held, or
/// nothing is written and the answer is [`Error::Changed`]: an edit that was
/// worked out and shown against a text is made on that text or not at all.
/// `waiting` is called once if another edit holds the lock, before this one
/// waits for it.
///
/// When the key holds a secret and the file is readable by anyone but its
/// owner, the file is restricted to its owner and `restricted` says so, so
/// the caller can tell the person.
pub fn apply(
    kind: FileKind,
    path: &Path,
    change: &Change,
    expected: Option<&str>,
    waiting: impl FnOnce(),
) -> Result<Applied, Error> {
    let checked = Checked::new(kind, change)?;
    let mut removed = false;
    let owner_only = checked.key.secret() && checked.value.is_some();
    let (before, after, restricted) = edit(kind, path, expected, waiting, owner_only, |text| {
        let (edited, was_removed) = checked.run(text)?;
        removed = was_removed;
        Ok(edited)
    })?;
    Ok(Applied {
        diff: diff::change(&checked.key, &before, &after),
        before,
        after,
        key: checked.key,
        removed,
        restricted,
    })
}

/// What [`apply`] would do, without writing anything or taking the lock.
pub fn preview(kind: FileKind, path: &Path, change: &Change) -> Result<Applied, Error> {
    let checked = Checked::new(kind, change)?;
    let target = real_path(path)?;
    let before = read_text(&target, Links::Follow)
        .map_err(Error::io(&target))?
        .unwrap_or_default();
    if Document::parse(before.as_str()).is_err() {
        check_text(kind, path, &before).map_err(Error::Invalid)?;
    }
    let (after, removed) = checked.run(&before)?;
    if after != before {
        check_text(kind, path, &after).map_err(Error::Invalid)?;
    }
    Ok(Applied {
        diff: diff::change(&checked.key, &before, &after),
        before,
        after,
        key: checked.key,
        removed,
        restricted: false,
    })
}

/// A validated replacement for just the two presentation fields. Construction
/// and application share the same source bytes, including unprojected keys.
pub struct BotPresentation {
    path: PathBuf,
    before: String,
    after: String,
}

impl BotPresentation {
    pub fn plan(
        path: &Path,
        before: &str,
        description: Option<String>,
        avatar: Option<crate::value::Avatar>,
    ) -> Result<Self, Error> {
        check_text(FileKind::Bot, path, before).map_err(Error::Invalid)?;
        let mut after = before.to_owned();
        for (field, value) in [
            ("description", description),
            ("avatar", avatar.map(|a| a.as_str().to_owned())),
        ] {
            let key = field.to_owned();
            let change = match value {
                Some(text) => Change::Set {
                    key,
                    value: crate::quote_string(&text),
                },
                None => Change::Unset { key },
            };
            after = Checked::new(FileKind::Bot, &change)?.run(&after)?.0;
        }
        check_text(FileKind::Bot, path, &after).map_err(Error::Invalid)?;
        Ok(Self {
            path: path.to_owned(),
            before: before.to_owned(),
            after,
        })
    }

    pub fn after(&self) -> &str {
        &self.after
    }

    pub fn diff(&self) -> String {
        // Context lines in a full-file diff can contain instructions or local paths.
        fn projection(text: &str) -> String {
            let Ok(doc) = Document::parse(text) else {
                return String::new();
            };
            let mut visible = DocumentMut::new();
            for key in ["description", "avatar"] {
                if let Some(value) = doc.get(key).and_then(Item::as_str) {
                    visible[key] = toml_edit::value(value);
                }
            }
            visible.to_string()
        }
        diff::unified(&projection(&self.before), &projection(&self.after))
    }

    /// One lock and one replacement, even when both operations are clears.
    pub fn apply(&self, waiting: impl FnOnce()) -> Result<(), Error> {
        edit(
            FileKind::Bot,
            &self.path,
            Some(&self.before),
            waiting,
            false,
            |_| Ok(self.after.clone()),
        )?;
        Ok(())
    }
}

impl std::fmt::Debug for BotPresentation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BotPresentation").finish_non_exhaustive()
    }
}

/// Reads the file (empty if missing), applies `change`, validates the result
/// and replaces the file atomically. Writes nothing, and checks nothing about
/// the file's permissions, when the text is unchanged, unless `owner_only`.
/// With `owner_only`, group and other access to the file is removed, and the
/// result says whether that changed anything. It also returns the text before
/// and after.
///
/// The whole read, validate and replace runs under an exclusive lock, so
/// concurrent edits from threads or processes each see the last one's result.
fn edit(
    kind: FileKind,
    path: &Path,
    expected: Option<&str>,
    waiting: impl FnOnce(),
    owner_only: bool,
    change: impl FnOnce(&str) -> Result<String, Error>,
) -> Result<(String, String, bool), Error> {
    let _lock = lock(path, waiting)?;
    let target = real_path(path)?;
    let text = read_text(&target, Links::Follow)
        .map_err(Error::io(&target))?
        .unwrap_or_default();
    if expected.is_some_and(|expected| expected != text) {
        return Err(Error::Changed(target));
    }
    if Document::parse(text.as_str()).is_err() {
        check_text(kind, path, &text).map_err(Error::Invalid)?;
    }
    let edited = change(&text)?;
    if edited == text {
        let restricted = if owner_only {
            restrict(&target).map_err(Error::io(&target))?
        } else {
            false
        };
        return Ok((text, edited, restricted));
    }
    check_text(kind, path, &edited).map_err(Error::Invalid)?;
    check_writable(&target)?;
    let restricted = write_atomic(&target, &edited, owner_only)?;
    Ok((text, edited, restricted))
}

/// Replaces the whole text of a file that has no schema, such as a soul, and
/// says the text before and after. A file that is not there is made. The read
/// and the replacement run under the same lock as [`apply`], with the same
/// `expected`, and the file is replaced whole or not at all.
pub fn replace_text(
    path: &Path,
    text: &str,
    expected: Option<&str>,
    waiting: impl FnOnce(),
) -> Result<(String, String), Error> {
    let _lock = lock(path, waiting)?;
    let target = real_path(path)?;
    let before = read_text(&target, Links::Follow)
        .map_err(Error::io(&target))?
        .unwrap_or_default();
    if expected.is_some_and(|expected| expected != before) {
        return Err(Error::Changed(target));
    }
    if before != text {
        check_writable(&target)?;
        write_atomic(&target, text, false)?;
    }
    Ok((before, text.to_owned()))
}

/// What a file of no schema holds now, empty when there is none.
pub fn read_file_text(path: &Path) -> Result<String, Error> {
    let target = real_path(path)?;
    Ok(read_text(&target, Links::Follow)
        .map_err(Error::io(&target))?
        .unwrap_or_default())
}

/// Removes group and other access from an existing file. Returns whether it
/// had any.
#[cfg(unix)]
fn restrict(path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = fs::metadata(path) else {
        return Ok(false);
    };
    let mode = meta.permissions().mode();
    let others = mode & 0o077;
    if others == 0 {
        return Ok(false);
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode - others))?;
    Ok(true)
}

#[cfg(not(unix))]
fn restrict(_: &Path) -> io::Result<bool> {
    Ok(false)
}

/// Refuses a file this user cannot write in place, found by trying to open it
/// for writing rather than by its mode bits, which miss a file whose owner
/// bits forbid writing and a file another user owns. The rename that replaces
/// the file needs only the directory's permission, so without this check it
/// would replace a file the user may not change.
fn check_writable(target: &Path) -> Result<(), Error> {
    match fs::OpenOptions::new().write(true).open(target) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            let reason = "the file is read-only for you, so botd does not change it";
            Err(Error::io(target)(io::Error::new(
                io::ErrorKind::PermissionDenied,
                reason,
            )))
        }
        Err(e) => Err(Error::io(target)(e)),
    }
}

/// Takes an exclusive advisory lock on `.<name>.lock` beside `path`, held
/// until the returned file is dropped. Calls `waiting` first when another
/// edit holds it.
///
/// The lock file sits beside the path botd resolved, inside its XDG config
/// directory, even when `path` is a symlink into a dotfiles repository, so
/// botd adds no file to that repository. It is never deleted: removing a lock
/// file while another process waits on it would let two editors in at once.
/// It is opened for reading when it exists, since locking needs no write
/// access, so a read-only lock file still works.
fn lock(path: &Path, waiting: impl FnOnce()) -> Result<fs::File, Error> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(Error::io(dir))?;
    let lock_path = dir.join(format!(".{}.lock", file_name(path)));
    let file = match fs::File::open(&lock_path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&lock_path),
        opened => opened,
    }
    .map_err(Error::io(&lock_path))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => {
            waiting();
            file.lock().map_err(Error::io(&lock_path))?;
        }
        Err(fs::TryLockError::Error(e)) => return Err(Error::io(&lock_path)(e)),
    }
    Ok(file)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The file a write should replace: the end of a chain of symlinks, so a
/// config file kept in a dotfiles repository stays linked. A link whose
/// target does not exist yet is written through, creating the target, when
/// the target's directory exists.
fn real_path(path: &Path) -> Result<PathBuf, Error> {
    let mut path = path.to_owned();
    for _ in 0..40 {
        match fs::read_link(&path) {
            Ok(target) => path = path.parent().unwrap_or(Path::new("")).join(target),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidInput
                ) =>
            {
                return Ok(path);
            }
            Err(e) => return Err(Error::io(&path)(e)),
        }
    }
    let looped = io::Error::other("too many levels of symbolic links");
    Err(Error::io(&path)(looped))
}

/// Writes a temporary file beside `path`, flushes it, and renames it over
/// `path`, so a crash leaves the old file or the new one, never a mix.
///
/// The temporary file is created readable only by its owner and takes the
/// old file's mode just before the rename, less any group and other access
/// when `owner_only`; a new file keeps owner-only. Returns whether it removed
/// access from the old file's mode. It
/// creates no directory: `path` may be a link's target outside the XDG
/// directories, where botd must not create any.
fn write_atomic(path: &Path, text: &str, owner_only: bool) -> Result<bool, Error> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().unwrap_or(Path::new("."));
    if !dir.is_dir() {
        let reason = "its directory does not exist, and botd creates directories only inside its XDG directories";
        return Err(Error::io(path)(io::Error::new(
            io::ErrorKind::NotFound,
            reason,
        )));
    }
    let name = file_name(path);
    let (tmp, mut file) = (0..64)
        .find_map(|_| {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let tmp = dir.join(format!(".{name}.{}.{n}.tmp", std::process::id()));
            match new_private_file().write(true).create_new(true).open(&tmp) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => None,
                opened => Some(opened.map(|file| (tmp, file))),
            }
        })
        .unwrap_or_else(|| Err(io::Error::other("no free temporary file name")))
        .map_err(Error::io(dir))?;
    let result = (|| {
        file.write_all(text.as_bytes())?;
        let mut restricted = false;
        if let Ok(meta) = fs::metadata(path) {
            let mut permissions = meta.permissions();
            if owner_only {
                restricted = restrict_mode(&mut permissions);
            }
            file.set_permissions(permissions)?;
        }
        file.sync_all()?;
        fs::rename(&tmp, path)?;
        fs::File::open(dir)?.sync_all()?;
        Ok(restricted)
    })();
    result.map_err(|e| {
        let _ = fs::remove_file(&tmp);
        Error::io(path)(e)
    })
}

#[cfg(unix)]
fn restrict_mode(permissions: &mut fs::Permissions) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let mode = permissions.mode();
    let others = mode & 0o077;
    permissions.set_mode(mode - others);
    others != 0
}

#[cfg(not(unix))]
fn restrict_mode(_: &mut fs::Permissions) -> bool {
    false
}

#[cfg(unix)]
fn new_private_file() -> fs::OpenOptions {
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = fs::OpenOptions::new();
    options.mode(0o600);
    options
}

#[cfg(not(unix))]
fn new_private_file() -> fs::OpenOptions {
    fs::OpenOptions::new()
}

fn with_document(
    text: &str,
    change: impl FnOnce(&mut DocumentMut) -> Result<(), Error>,
) -> Result<String, Error> {
    let mut doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| {
        Error::Invalid(vec![Diagnostic {
            origin: Origin::Argument,
            key: None,
            problem: Problem::Syntax(e.message().to_owned()),
        }])
    })?;
    change(&mut doc)?;
    Ok(doc.to_string())
}

fn navigate<'a>(root: &'a mut dyn TableLike, path: &[String]) -> Option<&'a mut dyn TableLike> {
    path.iter()
        .try_fold(root, |table, part| table.get_mut(part)?.as_table_like_mut())
}

/// Inserts `value` at `path`, creating tables as needed.
fn insert(doc: &mut DocumentMut, path: &[String], value: Value) -> Result<(), Error> {
    let (parents, last) = path.split_at(path.len() - 1);
    let mut table: &mut dyn TableLike = doc.as_table_mut();
    for (i, part) in parents.iter().enumerate() {
        let item = table.entry(part).or_insert_with(|| {
            let mut new = Table::new();
            new.set_implicit(i + 1 < parents.len());
            Item::Table(new)
        });
        table = item.as_table_like_mut().ok_or_else(|| {
            argument_error(
                &dotted(&path[..=i]),
                Problem::Invalid("is not a table in the file".into()),
            )
        })?;
    }
    match table.get_mut(&last[0]) {
        Some(Item::Value(old)) => {
            let decor = old.decor().clone();
            *old = value;
            *old.decor_mut() = decor;
        }
        Some(item) => *item = Item::Value(value),
        None => {
            table.insert(&last[0], Item::Value(value));
        }
    }
    Ok(())
}

/// Finds a key that sits on its own lines in a standard table: the byte
/// range of its value, and the range of its whole lines.
fn locate(text: &str, path: &KeyPath) -> Option<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    let doc = Document::parse(text).ok()?;
    let (parents, last) = path.split_at(path.len() - 1);
    let mut item = doc.as_item();
    for part in parents {
        item = item.as_table_like()?.get(part)?;
    }
    let Item::Table(table) = item else {
        return None;
    };
    if table.is_dotted() {
        return None;
    }
    let (key, Item::Value(value)) = table.get_key_value(&last[0])? else {
        return None;
    };
    let (key_span, value_span) = (key.span()?, value.span()?);
    let line_start = text[..key_span.start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[value_span.end..]
        .find('\n')
        .map_or(text.len(), |i| value_span.end + i + 1);
    let alone_before = text[line_start..key_span.start].trim().is_empty();
    let rest = text[value_span.end..line_end].trim();
    let alone_after = rest.is_empty() || rest.starts_with('#');
    (alone_before && alone_after).then_some((value_span, line_start..line_end))
}

fn splice_set(text: &str, path: &KeyPath, value: &Value) -> Option<String> {
    let (value_span, _) = locate(text, path)?;
    Some(format!(
        "{}{}{}",
        &text[..value_span.start],
        canonical(value),
        &text[value_span.end..]
    ))
}

fn splice_unset(text: &str, path: &KeyPath) -> Option<String> {
    let (_, lines) = locate(text, path)?;
    Some(format!("{}{}", &text[..lines.start], &text[lines.end..]))
}
