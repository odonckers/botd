//! Where botd keeps a profile's conversation files.

use std::path::{Path, PathBuf};

use botd_harness::domain::ThreadId;
use botd_loop::Conversation;

/// The file of conversation `id` of `profile`, under botd's data folder.
/// The profile name is written as a folder name, so no name can climb out.
pub fn file_of(data_dir: &Path, profile: &str, id: &str) -> PathBuf {
    let safe: String = profile
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    data_dir
        .join("conversations")
        .join(safe.trim_start_matches('.'))
        .join(format!("{id}.jsonl"))
}

/// Every conversation file of a profile, to find the one that serves a
/// thread.
pub fn find_by_thread(data_dir: &Path, profile: &str, thread: ThreadId) -> Option<Conversation> {
    let dir = file_of(data_dir, profile, "x").parent()?.to_owned();
    let wanted = thread.to_string();
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .filter_map(|p| Conversation::open(p).ok())
        .filter(|c| c.thread() == Some(wanted.as_str()))
        .max_by_key(|c| std::fs::metadata(c.path()).and_then(|m| m.modified()).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instance_name_cannot_climb_out_of_the_conversations_folder() {
        let path = file_of(Path::new("/data/botd"), "../../etc", "c1");
        assert_eq!(path, Path::new("/data/botd/conversations/_.._etc/c1.jsonl"));
    }
}
