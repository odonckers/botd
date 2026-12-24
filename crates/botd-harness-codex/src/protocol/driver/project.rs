//! Owner-approved source reads, exclusive file creation and reviewed replacement. The CLI never receives the project directory.
//! Inspect metadata for review. Only open the file after a one-shot approval.
mod check;
mod edit;
use crate::transport::FilePolicy;
pub(super) use check::{check_tool, checkable};
pub(super) use edit::{Reviewed, edit_tool};
use rustix::fs::{AtFlags, FileType, Mode, OFlags, Stat, fstat, open, openat, statat};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::CLOEXEC)
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW);
const EXTENSIONS: &str =
    "rs go py js mjs jsx ts tsx swift c h cpp hpp java kt rb css html sql sh md";

pub(super) fn tool() -> Value {
    json!({
        "type":"function", "name":"botd_read",
        "description":format!("Request one file from the owner's trusted project. The owner decides each time. Use a relative ASCII path without hidden components, spaces or links. UTF-8 up to 32 KiB. Extensions: {EXTENSIONS}."),
        "inputSchema":{"type":"object","additionalProperties":false,"required":["path"],
            "properties":{"path":{"type":"string","maxLength":128}}}
    })
}

pub(super) fn create_tool() -> Value {
    json!({
        "type":"function", "name":"botd_create",
        "description":format!("Propose one NEW file in the trusted project root. No subdirectories, hidden names or overwrites. Start the filename with a letter or digit. Use ASCII letters, digits, dot, underscore or hyphen. Extensions: {EXTENSIONS}. The owner reviews all content. Never include secrets."),
        "inputSchema":{"type":"object","additionalProperties":false,"required":["path","content"],
            "properties":{"path":{"type":"string","maxLength":128},"content":{"type":"string","description":"Printable ASCII, tabs and LF only","minLength":1,"maxLength":4096}}}
    })
}

pub(super) fn proposal(path: &str, content: &str) -> bool {
    allowed(path)
        && !path.contains('/')
        && path.as_bytes()[0].is_ascii_alphanumeric()
        && valid_content(content)
}

fn valid_content(content: &str) -> bool {
    (1..=4096).contains(&content.len())
        && content
            .bytes()
            .all(|b| matches!(b, b' '..=b'~' | b'\t' | b'\n'))
}

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

pub(super) fn allowed(path: &str) -> bool {
    path.len() <= 128
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
        && path
            .rsplit_once('.')
            .is_some_and(|(_, ext)| EXTENSIONS.split_whitespace().any(|e| e == ext))
}

pub(super) struct Project {
    root: File,
    path: PathBuf,
    pub(super) policy: FilePolicy,
    pub(super) reviewed: Option<Reviewed>,
}

pub(super) struct Ticket(Stat);

fn same_file(a: &Stat, b: &Stat) -> bool {
    a.st_dev == b.st_dev && a.st_ino == b.st_ino
}

impl Ticket {
    fn check(&self, other: &Stat) -> io::Result<()> {
        let a = &self.0;
        if !same_file(a, other)
            || a.st_mode != other.st_mode
            || other.st_nlink != 1
            || a.st_size != other.st_size
            || a.st_mtime != other.st_mtime
            || a.st_mtime_nsec != other.st_mtime_nsec
            || a.st_ctime != other.st_ctime
            || a.st_ctime_nsec != other.st_ctime_nsec
        {
            return Err(denied());
        }
        Ok(())
    }
}

impl Project {
    pub(super) fn open(path: &Path, policy: FilePolicy) -> io::Result<Self> {
        if !path.is_absolute() || path.parent().is_none() || path.canonicalize()? != path {
            return Err(denied());
        }
        let root = File::from(open(path, DIRECTORY, Mode::empty())?);
        Ok(Self {
            root,
            path: path.to_owned(),
            policy,
            reviewed: None,
        })
    }

    fn parent<'a>(&self, path: &'a str) -> io::Result<(File, &'a str)> {
        if !allowed(path) {
            return Err(denied());
        }
        let root = fstat(&self.root)?;
        if !same_file(
            &root,
            &statat(rustix::fs::CWD, &self.path, AtFlags::SYMLINK_NOFOLLOW)?,
        ) {
            return Err(denied());
        }
        let mut directory = self.root.try_clone()?;
        let mut parts = path.split('/');
        let name = parts.next_back().ok_or_else(denied)?;
        for part in parts {
            directory = openat(&directory, part, DIRECTORY, Mode::empty())?.into();
            if fstat(&directory)?.st_dev != root.st_dev {
                return Err(denied());
            }
        }
        Ok((directory, name))
    }

    // Resolve the name directly against the pinned root. A path that
    // existed at review time stays ineligible even if someone removes it.
    pub(super) fn vacant(&self, path: &str) -> bool {
        if path.contains('/') {
            return false;
        }
        self.parent(path).is_ok_and(|(dir, name)| {
            matches!(
                statat(dir, name, AtFlags::SYMLINK_NOFOLLOW),
                Err(rustix::io::Errno::NOENT)
            )
        })
    }

    pub(super) fn create(&self, path: &str, content: &str) -> io::Result<()> {
        if !matches!(self.policy, FilePolicy::Create) || !proposal(path, content) {
            return Err(denied());
        }
        let (dir, name) = self.parent(path)?;
        // EXCL closes the gap between reviewing an absent path and creation.
        // On a write error never unlink by name: it may already be replaced.
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mut file = File::from(openat(&dir, name, flags, Mode::RUSR | Mode::WUSR)?);
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        let written = self.inspect(path)?;
        written.check(&fstat(&file)?)?;
        if usize::try_from(written.0.st_size).ok() != Some(content.len()) {
            return Err(denied());
        }
        Ok(())
    }

    pub(super) fn inspect(&self, path: &str) -> io::Result<Ticket> {
        let (directory, name) = self.parent(path)?;
        let info = statat(directory, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if FileType::from_raw_mode(info.st_mode) != FileType::RegularFile
            || info.st_dev != fstat(&self.root)?.st_dev
            || info.st_nlink != 1
            || usize::try_from(info.st_size).map_err(|_| denied())? > FilePolicy::Source.limit()
        {
            return Err(denied());
        }
        Ok(Ticket(info))
    }

    pub(super) fn read(&self, path: &str, ticket: &Ticket) -> io::Result<String> {
        let (directory, name) = self.parent(path)?;
        ticket.check(&statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW)?)?;
        let flags =
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
        let mut file = File::from(openat(directory, name, flags, Mode::empty())?);
        ticket.check(&fstat(&file)?)?;
        let mut text = String::new();
        (&mut file)
            .take(FilePolicy::Source.limit() as u64 + 1)
            .read_to_string(&mut text)?;
        ticket.check(&fstat(&file)?)?;
        ticket.check(&self.inspect(path)?.0)?;
        if text.contains('\0') || text.len() > FilePolicy::Source.limit() {
            return Err(denied());
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn create_never_opens_an_existing_name_or_writes_outside_the_project() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("project");
        fs::create_dir(&root).unwrap();
        let read_only = Project::open(&root, FilePolicy::Source).unwrap();
        assert!(read_only.create("demo.rs", "no").is_err());
        let p = Project::open(&root, FilePolicy::Create).unwrap();
        for path in [
            "../outside.rs",
            "/x.rs",
            ".private.rs",
            "-q.rs",
            "src/x.rs",
            "config.toml",
            "",
        ] {
            assert!(p.create(path, "hello").is_err());
        }
        for content in [
            "",
            "hi\0",
            "\x1b[2J",
            "\r",
            "\u{202e}",
            "\u{7f}",
            &"x".repeat(4097),
        ] {
            assert!(p.create("demo.rs", content).is_err());
        }
        assert!(p.vacant("demo.rs"));
        let original = "fn main() {}\n";
        p.create("demo.rs", original).unwrap();
        assert!(!p.vacant("demo.rs"));
        assert!(p.create("demo.rs", "replacement").is_err());
        assert_eq!(fs::read_to_string(root.join("demo.rs")).unwrap(), original);
        assert_eq!(
            fs::metadata(root.join("demo.rs"))
                .unwrap()
                .permissions()
                .mode()
                & 0o177,
            0
        );
        let outside = dir.path().join("outside.rs");
        symlink(&outside, root.join("link.rs")).unwrap();
        assert!(!p.vacant("link.rs"));
        assert!(p.create("link.rs", "no").is_err());
        assert!(!outside.exists());
        fs::rename(&root, dir.path().join("moved")).unwrap();
        fs::create_dir(&root).unwrap();
        assert!(p.create("other.rs", "no").is_err());
        assert!(!root.join("other.rs").exists());
        assert!(!dir.path().join("moved/other.rs").exists());
    }

    #[test]
    fn source_paths_require_visible_relative_names() {
        for bad in [
            "../file.rs",
            "/root.rs",
            ".private.rs",
            ".git/config.rs",
            "src//x.rs",
            "src/./x.rs",
            "src/../x.rs",
            "src/x.rs/",
            "A\nB.rs",
            "foo\\bar.rs",
            "private.env",
            "auth.json",
            "config.toml",
            "id_rsa",
            "foo\u{202e}rs.rs",
        ] {
            assert!(!allowed(bad), "{bad:?}");
        }
        assert!(!allowed(&format!("{}.rs", "a".repeat(130))));
        assert!(allowed("src/lib.rs"));
    }

    #[test]
    fn read_checks_file_identity_and_project_even_after_review() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("project");
        fs::create_dir_all(root.join("src")).unwrap();
        let project = Project::open(&root, FilePolicy::Source).unwrap();
        let name = "src/lib.rs";
        let file = root.join(name);
        fs::write(&file, "original").unwrap();
        let ticket = project.inspect(name).unwrap();
        assert_eq!(project.read(name, &ticket).unwrap(), "original");
        fs::rename(&file, root.join("old.rs")).unwrap();
        fs::write(&file, "replaced").unwrap();
        assert!(project.read(name, &ticket).is_err());
        let ticket = project.inspect(name).unwrap();
        fs::write(&file, "updated after review").unwrap();
        assert!(project.read(name, &ticket).is_err());
        let ticket = project.inspect(name).unwrap();
        fs::rename(&root, root.with_extension("old")).unwrap();
        fs::create_dir(&root).unwrap();
        assert!(project.read(name, &ticket).is_err());
    }

    #[test]
    fn aliases_links_and_non_source_bytes_cannot_supply_a_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let project = Project::open(&root, FilePolicy::Source).unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "text").unwrap();
        symlink("src", root.join("via")).unwrap();
        symlink("src/lib.rs", root.join("link.rs")).unwrap();
        assert!(project.inspect("via/lib.rs").is_err());
        assert!(project.inspect("link.rs").is_err());
        let ticket = project.inspect("src/lib.rs").unwrap();
        fs::hard_link(root.join("src/lib.rs"), root.join("alias.rs")).unwrap();
        assert!(project.inspect("alias.rs").is_err());
        assert!(project.read("src/lib.rs", &ticket).is_err());
        fs::create_dir(root.join("dir.rs")).unwrap();
        assert!(project.inspect("dir.rs").is_err());
        fs::write(
            root.join("huge.rs"),
            vec![b'x'; FilePolicy::Source.limit() + 1],
        )
        .unwrap();
        assert!(project.inspect("huge.rs").is_err());
        for bytes in [b"\x00".as_slice(), b"\xff"] {
            fs::write(root.join("binary.rs"), bytes).unwrap();
            let ticket = project.inspect("binary.rs").unwrap();
            assert!(project.read("binary.rs", &ticket).is_err());
        }
    }
}
