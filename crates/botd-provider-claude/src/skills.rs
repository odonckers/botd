//! Hands botd's skills to Claude Code as a plugin folder.
//!
//! The CLI takes skills from a plugin directory given with `--plugin-dir`.
//! The folder is made inside botd's own private folder, which no other user
//! can enter or pre-create, and is removed when the session that has it
//! closes, so that nothing is ever written into the user's project or left
//! in a folder every user shares.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use botd_provider::{ProcessLedger, Skill};

/// The plugin's name; its skills show as `botd:<skill>`.
const PLUGIN: &str = "botd";

/// The flags that load the plugin in `dir`.
pub fn plugin_args(dir: &Path) -> Vec<OsString> {
    vec!["--plugin-dir".into(), dir.into()]
}

/// A plugin folder that is removed when it is dropped.
pub struct PluginFolder(PathBuf);

impl PluginFolder {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for PluginFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Writes `skills` as a plugin in a folder of its own, and returns it, or
/// `None` when there is nothing to hand over. Each call makes a new folder,
/// so a thread opened twice at once has two.
pub fn write(ledger: &ProcessLedger, skills: &[Skill]) -> io::Result<Option<PluginFolder>> {
    if skills.is_empty() {
        return Ok(None);
    }
    let dir = ledger.scratch_folder("skills")?;
    let folder = PluginFolder(dir);
    write_into(&folder.0, skills)?;
    Ok(Some(folder))
}

fn write_into(dir: &Path, skills: &[Skill]) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    match std::fs::remove_dir_all(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut private = std::fs::DirBuilder::new();
    private.recursive(true).mode(0o700);
    private.create(dir.join(".claude-plugin"))?;
    let manifest = serde_json::json!({
        "name": PLUGIN,
        "description": "What botd teaches the agents it runs",
        "version": "1.0.0",
    });
    std::fs::write(
        dir.join(".claude-plugin").join("plugin.json"),
        manifest.to_string(),
    )?;
    for skill in skills {
        let folder = dir.join("skills").join(&skill.name);
        private.create(&folder)?;
        let text = format!(
            "---\nname: {}\ndescription: {}\n---\n\n{}\n",
            skill.name,
            skill.description.replace('\n', " "),
            skill.body.trim_end()
        );
        std::fs::write(folder.join("SKILL.md"), text)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skill_is_written_as_a_plugin_and_nothing_else() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("plugin");
        let skill = Skill {
            name: "botd".to_owned(),
            description: "Use botd\nhere".to_owned(),
            body: "# botd\n".to_owned(),
        };
        write_into(&dir, std::slice::from_ref(&skill)).unwrap();
        let manifest = std::fs::read_to_string(dir.join(".claude-plugin/plugin.json")).unwrap();
        assert!(manifest.contains("\"name\":\"botd\""));
        let text = std::fs::read_to_string(dir.join("skills/botd/SKILL.md")).unwrap();
        assert_eq!(
            text,
            "---\nname: botd\ndescription: Use botd here\n---\n\n# botd\n"
        );
        // Written again, it holds only what it is given.
        write_into(&dir, &[]).unwrap();
        assert!(!dir.join("skills/botd").exists());
    }

    #[test]
    fn no_skills_write_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let ledger = ProcessLedger::open(
            &tmp.path().join("ledger"),
            botd_provider::ServerInstanceId::random(),
        )
        .unwrap();
        assert!(write(&ledger, &[]).unwrap().is_none());
    }

    #[test]
    fn a_folder_is_private_its_own_and_gone_when_dropped() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let ledger = ProcessLedger::open(
            &tmp.path().join("ledger"),
            botd_provider::ServerInstanceId::random(),
        )
        .unwrap();
        let skill = Skill {
            name: "botd".to_owned(),
            description: "d".to_owned(),
            body: "b".to_owned(),
        };
        let one = write(&ledger, std::slice::from_ref(&skill))
            .unwrap()
            .unwrap();
        let two = write(&ledger, std::slice::from_ref(&skill))
            .unwrap()
            .unwrap();
        assert_ne!(one.path(), two.path());
        let mode = std::fs::metadata(one.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
        assert!(one.path().starts_with(tmp.path()));
        let gone = one.path().to_owned();
        drop(one);
        assert!(!gone.exists());
        assert!(two.path().join("skills/botd/SKILL.md").exists());
    }
}
