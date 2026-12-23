//! The tools botd offers a model, by kind, and the system prompt that names
//! them. The prompt is short and says what a tool does, as pi's does; the
//! bot's soul, instructions and memory reach the model in the user's
//! message, where the engine puts them.

use std::fmt::Write as _;
use std::path::Path;

use botd_harness::Skill;
use botd_harness::domain::{ToolKind, Tools};
use serde_json::json;

use botd_loop::ToolDef;

fn def(name: &str, description: &str, parameters: serde_json::Value) -> ToolDef {
    ToolDef {
        name: name.to_owned(),
        description: description.to_owned(),
        parameters,
    }
}

/// The built-in tools of one kind. `search` is offered only when the
/// profile has a search script.
pub fn of_kind(kind: ToolKind, has_search: bool) -> Vec<ToolDef> {
    match kind {
        ToolKind::Read => vec![
            def(
                "read",
                "Read a file. Output is cut at 2000 lines or 50KB; use offset and limit to page through a large file.",
                json!({"type": "object", "properties": {
                    "path": {"type": "string", "description": "Path to the file (relative or absolute)"},
                    "offset": {"type": "integer", "description": "Line to start from (1-indexed)"},
                    "limit": {"type": "integer", "description": "Maximum number of lines"},
                }, "required": ["path"]}),
            ),
            def(
                "grep",
                "Search file contents for a regular expression. Returns file:line: text. Respects .gitignore. At most 100 matches by default.",
                json!({"type": "object", "properties": {
                    "pattern": {"type": "string", "description": "Regular expression, or literal text with literal=true"},
                    "path": {"type": "string", "description": "File or directory to search (default: the working directory)"},
                    "glob": {"type": "string", "description": "Only files whose path or name matches, such as *.rs"},
                    "ignore_case": {"type": "boolean"},
                    "literal": {"type": "boolean"},
                    "context": {"type": "integer", "description": "Lines of context around each match"},
                    "limit": {"type": "integer", "description": "Maximum matches (default 100)"},
                }, "required": ["pattern"]}),
            ),
            def(
                "find",
                "Find files by glob pattern, such as *.rs or src/**/*.ts. Respects .gitignore. At most 1000 results by default.",
                json!({"type": "object", "properties": {
                    "pattern": {"type": "string"},
                    "path": {"type": "string", "description": "Directory to search (default: the working directory)"},
                    "limit": {"type": "integer"},
                }, "required": ["pattern"]}),
            ),
            def(
                "ls",
                "List a directory, sorted, directories with a trailing /. At most 500 entries by default.",
                json!({"type": "object", "properties": {
                    "path": {"type": "string", "description": "Directory (default: the working directory)"},
                    "limit": {"type": "integer"},
                }}),
            ),
        ],
        ToolKind::Edit => vec![
            def(
                "edit",
                "Edit a file by exact text replacement. Each old_text must match exactly one place in the file as it was before any edit.",
                json!({"type": "object", "properties": {
                    "path": {"type": "string"},
                    "edits": {"type": "array", "items": {"type": "object", "properties": {
                        "old_text": {"type": "string", "description": "Exact text to replace; must be unique in the file"},
                        "new_text": {"type": "string"},
                    }, "required": ["old_text", "new_text"]}},
                }, "required": ["path", "edits"]}),
            ),
            def(
                "write",
                "Write a file, creating it and its folders, or replacing it whole.",
                json!({"type": "object", "properties": {
                    "path": {"type": "string"},
                    "content": {"type": "string"},
                }, "required": ["path", "content"]}),
            ),
        ],
        ToolKind::Shell => vec![def(
            "bash",
            "Run a shell command in the working directory. Returns standard output and standard error together, cut to the last 2000 lines or 50KB. Anything the command leaves running ends with it.",
            json!({"type": "object", "properties": {
                "command": {"type": "string"},
                "timeout": {"type": "integer", "description": "Seconds before the command is killed (default: none)"},
            }, "required": ["command"]}),
        )],
        ToolKind::Web => {
            let mut tools = vec![def(
                "fetch",
                "Fetch a web page or file by URL. HTML is reduced to its text.",
                json!({"type": "object", "properties": {
                    "url": {"type": "string"},
                }, "required": ["url"]}),
            )];
            if has_search {
                tools.push(def(
                    "search",
                    "Search the web. Returns results as text.",
                    json!({"type": "object", "properties": {
                        "query": {"type": "string"},
                    }, "required": ["query"]}),
                ));
            }
            tools
        }
    }
}

/// Every tool the thread's kinds allow.
pub fn offered(tools: &Tools, has_search: bool) -> Vec<ToolDef> {
    tools
        .iter()
        .flat_map(|kind| of_kind(kind, has_search))
        .collect()
}

/// The kind a built-in tool belongs to.
pub fn kind_of(name: &str) -> Option<ToolKind> {
    Some(match name {
        "read" | "grep" | "find" | "ls" => ToolKind::Read,
        "edit" | "write" => ToolKind::Edit,
        "bash" => ToolKind::Shell,
        "fetch" | "search" => ToolKind::Web,
        _ => return None,
    })
}

/// Project instructions are read only from a project the user trusts, and
/// no more than this much of them.
const INSTRUCTIONS_BYTES: usize = 32 * 1024;

/// The system prompt: a short preamble, the tools in use, a few rules, the
/// skills botd hands the agent, the project's own instructions, the date and
/// the folder.
pub fn system_prompt(
    tools: &[ToolDef],
    cwd: &Path,
    trusted: bool,
    skills: &[Skill],
    today: &str,
) -> String {
    let mut prompt = String::from(
        "You are an assistant running inside botd. Answer the current request directly.\n",
    );
    if tools.is_empty() {
        prompt.push_str("\nYou have no tools in this conversation. Answer from what you know.\n");
    } else {
        prompt.push_str("\nTools available when needed:\n");
        for tool in tools {
            let first = tool.description.split(". ").next().unwrap_or_default();
            let _ = writeln!(prompt, "- {}: {}", tool.name, first.trim_end_matches('.'));
        }
        prompt.push_str(
            "\nRules:\n\
             - If the request can be answered from the supplied information, reply in plain text in the requested format.\n\
             - For coding tasks, use the tools to inspect files, run commands and change code.\n\
             - Use read to look at files, not cat or sed.\n\
             - Use edit for precise changes and write for whole files.\n\
             - Be concise. Show file paths clearly when you speak of files.\n",
        );
    }
    if let Some(text) = botd_harness::skills_text(skills) {
        let _ = write!(prompt, "\n{text}\n");
    }
    if trusted && let Some(text) = instructions(cwd) {
        prompt.push_str("\n<project_instructions>\n");
        prompt.push_str(text.trim_end());
        prompt.push_str("\n</project_instructions>\n");
    }
    let _ = write!(
        prompt,
        "
Current date: {today}
Current working directory: {}
",
        cwd.display()
    );
    prompt
}

/// `AGENTS.md`, or else `CLAUDE.md`, of the project folder.
fn instructions(cwd: &Path) -> Option<String> {
    ["AGENTS.md", "CLAUDE.md"].iter().find_map(|name| {
        let bytes = std::fs::read(cwd.join(name)).ok()?;
        let bytes = &bytes[..bytes.len().min(INSTRUCTIONS_BYTES)];
        Some(String::from_utf8_lossy(bytes).into_owned())
    })
}

/// Today's date in UTC as `YYYY-MM-DD`.
pub fn today() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_offers_only_its_own_tools_and_search_needs_a_script() {
        let names =
            |tools: Vec<ToolDef>| -> Vec<String> { tools.into_iter().map(|t| t.name).collect() };
        assert_eq!(names(of_kind(ToolKind::Shell, false)), ["bash"]);
        assert_eq!(names(of_kind(ToolKind::Web, false)), ["fetch"]);
        assert_eq!(names(of_kind(ToolKind::Web, true)), ["fetch", "search"]);
        let only: Tools = [ToolKind::Read].into_iter().collect();
        assert_eq!(names(offered(&only, true)), ["read", "grep", "find", "ls"]);
    }

    #[test]
    fn project_instructions_are_read_only_from_a_trusted_project() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("AGENTS.md"), "Use tabs.").unwrap();
        let trusted = system_prompt(&[], dir.path(), true, &[], "2026-01-02");
        let untrusted = system_prompt(&[], dir.path(), false, &[], "2026-01-02");
        assert!(trusted.contains("Use tabs."));
        assert!(!untrusted.contains("Use tabs."));
        assert!(trusted.contains("Current date: 2026-01-02"));
    }

    #[test]
    fn skills_are_in_the_system_prompt_as_blocks_before_the_date() {
        let dir = tempfile::tempdir().unwrap();
        let skill = Skill {
            name: "botd".to_owned(),
            description: "What botd is.".to_owned(),
            body: "You run under botd.\n".to_owned(),
        };
        let with = system_prompt(&[], dir.path(), false, &[skill], "2026-01-02");
        let block = "<skill name=\"botd\">\nYou run under botd.\n</skill>";
        assert!(with.contains(block), "{with}");
        assert!(with.find(block) < with.find("Current date"));
        assert!(!system_prompt(&[], dir.path(), false, &[], "2026-01-02").contains("<skill"));
    }

    #[test]
    fn offering_tools_still_allows_a_direct_answer() {
        let tools = of_kind(ToolKind::Read, false);
        let prompt = system_prompt(&tools, Path::new("."), false, &[], "2026-01-02");
        assert!(prompt.contains("reply in plain text in the requested format"));
        assert!(prompt.contains("- read:"));
        assert!(prompt.contains("For coding tasks"));
    }

    #[test]
    fn the_date_is_a_civil_date() {
        assert_eq!(today().len(), 10);
    }
}
