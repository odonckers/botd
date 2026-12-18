//! Hands botd's skills to Claude Code as a plugin folder.
//!
//! The CLI takes skills from a plugin directory given with `--plugin-dir`.
//! The folder lives under the machine's temporary directory, private to the
//! user, so that nothing is ever written into the user's project.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use botd_provider::Skill;
use botd_provider::domain::ThreadId;

/// The plugin's name; its skills show as `botd:<skill>`.
const PLUGIN: &str = "botd";

/// The flags that load the plugin in `dir`.
pub fn plugin_args(dir: &Path) -> Vec<OsString> {
    vec!["--plugin-dir".into(), dir.into()]
}

/// The private folder the thread's plugin is written to.
fn root(thread: ThreadId) -> PathBuf {
    let uid = rustix::process::geteuid().as_raw();
    std::env::temp_dir()
        .join(format!("botd-skills-{uid}"))
        .join(thread.to_string())
}

/// Writes `skills` as a plugin for `thread` and returns its folder, or
/// `None` when there is nothing to hand over. The folder is made again each
/// time, so it holds exactly these skills.
pub fn write(thread: ThreadId, skills: &[Skill]) -> io::Result<Option<PathBuf>> {
    if skills.is_empty() {
        return Ok(None);
    }
    let dir = root(thread);
    write_into(&dir, skills)?;
    Ok(Some(dir))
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
        assert_eq!(write(ThreadId::from_u128(1), &[]).unwrap(), None);
    }
}
