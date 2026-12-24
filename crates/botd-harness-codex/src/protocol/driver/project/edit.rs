//! One edit consumes one approved read. Never truncate a live source file.
use super::{FilePolicy, Project, Ticket, allowed, denied};
use botd_harness::domain::{RequestId, TurnId};
use serde_json::{Value, json};
use std::io;

pub(in super::super) fn edit_tool() -> Value {
    json!({
        "type":"function","name":"botd_edit",
        "description":"Replace one existing source file. First request botd_read for the same path in this turn. Each replacement requires a fresh read and separate owner approval. Supply the complete new file, up to 4096 bytes of printable ASCII, tabs and LF. Never include secrets.",
        "inputSchema":{"type":"object","additionalProperties":false,"required":["path","content"],
            "properties":{"path":{"type":"string","maxLength":128},
            "content":{"type":"string","minLength":1,"maxLength":4096}}}
    })
}

pub(in super::super) struct Reviewed {
    turn: TurnId,
    path: String,
    ticket: Ticket,
    before: String,
}

impl Project {
    pub(in super::super) fn remember(
        &mut self,
        turn: TurnId,
        path: &str,
        ticket: Ticket,
        text: &str,
    ) {
        self.reviewed = (matches!(self.policy, FilePolicy::Edit | FilePolicy::Check)
            && text.len() <= 4096)
            .then(|| Reviewed {
                turn,
                path: path.into(),
                ticket,
                before: text.into(),
            });
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn verify_contents(file: &std::fs::File, expected: &str) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    let mut buf = vec![0; expected.len()];
    file.read_exact_at(&mut buf, 0)?;
    if buf != expected.as_bytes() || file.metadata()?.len() != expected.len() as u64 {
        return Err(denied());
    }
    Ok(())
}

// A concurrent fork can keep a duplicate alive until exec, even with
// CLOEXEC. Release each lock explicitly on every exit from the edit.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct EditLock<'a>(&'a std::fs::File);

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl<'a> EditLock<'a> {
    fn acquire(file: &'a std::fs::File) -> io::Result<Self> {
        file.try_lock().map_err(|_| denied())?;
        Ok(Self(file))
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Drop for EditLock<'_> {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl Reviewed {
    pub(in super::super) fn permits(&self, turn: TurnId, path: &str, content: &str) -> bool {
        turn == self.turn
            && path == self.path
            && allowed(path)
            && self.before != content
            && super::valid_content(content)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(in super::super) fn replace(
        self,
        project: &Project,
        request: RequestId,
        turn: TurnId,
        path: &str,
        content: &str,
    ) -> io::Result<()> {
        use super::{AtFlags, File, Mode, OFlags, Write, fstat, openat, same_file, statat};
        use rustix::fs::{RenameFlags, fchmod, flistxattr_query, renameat_with, unlinkat};
        if !matches!(project.policy, FilePolicy::Edit | FilePolicy::Check)
            || !self.permits(turn, path, content)
        {
            return Err(denied());
        }
        let (dir, name) = project.parent(path)?;
        let ticket = self.ticket;
        let old = &ticket.0;
        let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
        let nofollow = AtFlags::SYMLINK_NOFOLLOW;
        ticket.check(&statat(&dir, name, nofollow)?)?;
        let original = File::from(openat(&dir, name, flags | OFlags::RDWR, Mode::empty())?);
        let _source_lock = EditLock::acquire(&original)?;
        ticket.check(&fstat(&original)?)?;
        let mode = Mode::from_raw_mode(old.st_mode);
        let private = Mode::RUSR | Mode::WUSR;
        if !mode.contains(private)
            || !(mode - (private | Mode::RGRP | Mode::ROTH)).is_empty()
            || flistxattr_query(&original)? != 0
            || project.read(path, &ticket)? != self.before
        {
            return Err(denied());
        }
        let stage = format!(".botd-edit-{request}");
        let new = File::from(openat(
            &dir,
            stage.as_str(),
            flags | OFlags::CREATE | OFlags::EXCL | OFlags::RDWR,
            private,
        )?);
        let staged = fstat(&new)?;
        // Keep the staged file locked through exchange and verification.
        // A failed acquisition still goes through the guarded cleanup below.
        let stage_lock = EditLock::acquire(&new);
        let result = (|| -> io::Result<()> {
            if stage_lock.is_err()
                || staged.st_uid != old.st_uid
                || staged.st_gid != old.st_gid
                || flistxattr_query(&new)? != 0
            {
                return Err(denied());
            }
            (&new).write_all(content.as_bytes())?;
            fchmod(&new, mode)?;
            new.sync_all()?;
            ticket.check(&project.inspect(path)?.0)?;
            ticket.check(&fstat(&original)?)?;
            let ready = Ticket(fstat(&new)?);
            verify_contents(&new, content)?;
            ready.check(&statat(&dir, stage.as_str(), nofollow)?)?;
            ticket.check(&statat(&dir, name, nofollow)?)?;
            // Both names must exist. Keep the displaced inode until verified.
            renameat_with(&dir, stage.as_str(), &dir, name, RenameFlags::EXCHANGE)?;
            Ok(())
        })();
        if let Err(error) = result {
            if statat(&dir, stage.as_str(), nofollow).is_ok_and(|s| same_file(&staged, &s)) {
                let _ = unlinkat(&dir, stage.as_str(), AtFlags::empty());
            }
            return Err(error);
        }
        // Exchange changes ctime. If a writer raced the final check, preserve
        // the displaced version for recovery rather than unlinking it.
        dir.sync_all()?;
        verify_contents(&original, &self.before)?;
        verify_contents(&new, content)?;
        let displaced = statat(&dir, stage.as_str(), nofollow)?;
        if !same_file(old, &displaced)
            || displaced.st_nlink != 1
            || displaced.st_mode != old.st_mode
            || !same_file(&staged, &project.inspect(path)?.0)
        {
            return Err(denied());
        }
        unlinkat(&dir, stage.as_str(), AtFlags::empty())?;
        dir.sync_all()
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(in super::super) fn replace(
        self,
        _: &Project,
        _: RequestId,
        _: TurnId,
        _: &str,
        _: &str,
    ) -> io::Result<()> {
        Err(denied())
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };
    const REQUEST: RequestId = RequestId::from_u128(41);
    const TURN: TurnId = TurnId::from_u128(72);

    fn read(project: &mut Project) -> Reviewed {
        let ticket = project.inspect("source.rs").unwrap();
        let text = project.read("source.rs", &ticket).unwrap();
        project.remember(TURN, "source.rs", ticket, &text);
        project.reviewed.take().unwrap()
    }

    #[test]
    fn a_read_is_bound_to_the_exact_path_and_turn_and_cannot_create() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let file = root.join("source.rs");
        fs::write(&file, "before").unwrap();
        let mut project = Project::open(&root, FilePolicy::Edit).unwrap();
        assert!(project.create("other.rs", "new").is_err());
        let approved = read(&mut project);
        assert!(project.reviewed.is_none());
        assert!(!approved.permits(TurnId::from_u128(73), "source.rs", "after"));
        assert!(!approved.permits(TURN, "other.rs", "after"));
        for bad in ["", "before", "x\x1b", &"x".repeat(4097)] {
            assert!(!approved.permits(TURN, "source.rs", bad));
        }
        fs::remove_file(&file).unwrap();
        assert!(
            approved
                .replace(&project, REQUEST, TURN, "source.rs", "after")
                .is_err()
        );
        assert!(!file.exists());
    }

    #[test]
    fn stale_file_link_lock_or_reserved_stage_never_permits_a_write() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let file = root.join("source.rs");
        let prior = root.join("prior.rs");
        let mut project = Project::open(&root, FilePolicy::Edit).unwrap();
        let replace = |p: &Project, approval: Reviewed| {
            approval.replace(p, REQUEST, TURN, "source.rs", "after")
        };
        fs::write(&file, "before").unwrap();
        let first = read(&mut project);
        fs::rename(&file, &prior).unwrap();
        symlink(&prior, &file).unwrap();
        assert!(replace(&project, first).is_err());
        fs::remove_file(&file).unwrap();
        fs::rename(&prior, &file).unwrap();
        let second = read(&mut project);
        fs::hard_link(&file, &prior).unwrap();
        assert!(replace(&project, second).is_err());
        fs::remove_file(&prior).unwrap();
        let locked = fs::File::open(&file).unwrap();
        let held = EditLock::acquire(&locked).unwrap();
        // Model the descriptor a concurrently starting child can hold
        // until exec. Closing the parent descriptor alone retains the lock.
        let inherited = locked.try_clone().unwrap();
        let third = read(&mut project);
        assert!(replace(&project, third).is_err());
        drop(held);
        drop(locked);
        let stage = root.join(format!(".botd-edit-{REQUEST}"));
        fs::write(&stage, "unrelated").unwrap();
        let fourth = read(&mut project);
        assert!(replace(&project, fourth).is_err());
        assert_eq!(fs::read_to_string(&stage).unwrap(), "unrelated");
        fs::remove_file(stage).unwrap();
        for mode in [0o400, 0o700, 0o666] {
            fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
            let decision = read(&mut project);
            assert!(replace(&project, decision).is_err());
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), "before");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        let valid = read(&mut project);
        replace(&project, valid).unwrap();
        drop(inherited);
        assert_eq!(fs::read_to_string(&file).unwrap(), "after");
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o640
        );
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    }
}
