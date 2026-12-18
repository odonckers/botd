//! The file tools: `read`, `grep`, `find`, `ls`, `edit` and `write`. Each
//! takes the model's JSON arguments and answers with text, or with the
//! reason it failed, which the model reads and may act on.
//!
//! Paths are relative to the thread's folder, or absolute. botd runs no
//! sandbox of its own, so a path may name any file the server's user can.
//! The output caps are pi's: 2000 lines or 50 KiB, whichever comes first.

use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

use ignore::WalkBuilder;
use regex::RegexBuilder;
use serde::Deserialize;
use serde_json::Value;

use crate::guard::Guard;

pub const MAX_LINES: usize = 2000;
pub const MAX_BYTES: usize = 50 * 1024;
const GREP_LIMIT: usize = 100;
const FIND_LIMIT: usize = 1000;
const LS_LIMIT: usize = 500;
const GREP_LINE_CHARS: usize = 500;

/// What a tool says back.
pub type ToolResult = Result<String, String>;

fn args<T: for<'de> Deserialize<'de>>(value: &Value) -> Result<T, String> {
    serde_json::from_value(value.clone()).map_err(|e| format!("bad arguments: {e}"))
}

pub fn resolve(cwd: &Path, path: &str) -> PathBuf {
    let path = Path::new(path);
    if path.is_absolute() {
        path.to_owned()
    } else {
        cwd.join(path)
    }
}

/// `path` made absolute with every symlink in it resolved, as far as it
/// exists: the rest, which a `write` would create, is joined to the
/// resolved part with its `.` and `..` folded in. This is the file a call
/// would really touch.
pub fn real_path(path: &Path) -> PathBuf {
    if let Ok(real) = path.canonicalize() {
        return real;
    }
    let Some((base, rest)) = path.ancestors().find_map(|a| {
        let real = a.canonicalize().ok()?;
        Some((real, path.strip_prefix(a).ok()?.to_owned()))
    }) else {
        return path.to_owned();
    };
    let mut real = base;
    for part in rest.components() {
        match part {
            Component::Normal(name) => real.push(name),
            Component::ParentDir => {
                real.pop();
            }
            _ => {}
        }
    }
    real
}

/// The first lines of `text` within the caps, and whether it was cut.
pub fn head(text: &str) -> (String, bool) {
    let mut out = String::new();
    for (n, line) in text.split_inclusive('\n').enumerate() {
        if n >= MAX_LINES || out.len() + line.len() > MAX_BYTES {
            return (out, true);
        }
        out.push_str(line);
    }
    (out, false)
}

/// The last lines of `text` within the caps, and whether it was cut.
pub fn tail(text: &str) -> (String, bool) {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut kept = 0;
    let mut bytes = 0;
    for line in lines.iter().rev() {
        if kept >= MAX_LINES || bytes + line.len() > MAX_BYTES {
            break;
        }
        bytes += line.len();
        kept += 1;
    }
    if kept == lines.len() {
        return (text.to_owned(), false);
    }
    let mut out: String = lines[lines.len() - kept..].concat();
    if kept == 0 {
        // One line longer than the cap: keep its end.
        let last = lines.last().copied().unwrap_or_default();
        let mut from = last.len().saturating_sub(MAX_BYTES);
        while !last.is_char_boundary(from) {
            from += 1;
        }
        last[from..].clone_into(&mut out);
    }
    (out, true)
}

/// Runs the file tool `name`, once the path it names is known to be one the
/// model may touch.
pub fn call(cwd: &Path, guard: &Guard, name: &str, input: &Value) -> ToolResult {
    let default = matches!(name, "grep" | "find" | "ls").then_some(".");
    let path = input.get("path").and_then(Value::as_str).or(default);
    if let Some(path) = path {
        guard.check(&resolve(cwd, path))?;
    }
    match name {
        "read" => read(cwd, input),
        "grep" => grep(cwd, guard, input),
        "find" => find(cwd, guard, input),
        "ls" => ls(cwd, input),
        "edit" => edit(cwd, input),
        "write" => write(cwd, input),
        other => Err(format!("There is no file tool called `{other}`.")),
    }
}

#[derive(Deserialize)]
struct ReadArgs {
    path: String,
    offset: Option<usize>,
    limit: Option<usize>,
}

pub fn read(cwd: &Path, input: &Value) -> ToolResult {
    let a: ReadArgs = args(input)?;
    let path = resolve(cwd, &a.path);
    if path.is_dir() {
        return Err(format!("{} is a directory: use ls", a.path));
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", a.path))?;
    let text = String::from_utf8_lossy(&bytes);
    let all: Vec<&str> = text.split_inclusive('\n').collect();
    let start = a.offset.unwrap_or(1).max(1) - 1;
    if start >= all.len() && !all.is_empty() {
        return Err(format!(
            "offset {} is past the end of the file, which has {} lines",
            start + 1,
            all.len()
        ));
    }
    let wanted: String = all
        .iter()
        .skip(start)
        .take(a.limit.unwrap_or(usize::MAX))
        .copied()
        .collect();
    let (mut out, cut) = head(&wanted);
    let shown = out.split_inclusive('\n').count();
    let stopped_early = a.limit.is_some_and(|l| start + l < all.len());
    if cut || stopped_early {
        let next = start + shown + 1;
        let _ = write!(
            out,
            "\n[Showing lines {}-{} of {}. Use offset={next} to continue.]",
            start + 1,
            start + shown,
            all.len()
        );
    }
    Ok(out)
}

#[derive(Deserialize)]
struct GrepArgs {
    pattern: String,
    path: Option<String>,
    glob: Option<String>,
    #[serde(default)]
    ignore_case: bool,
    #[serde(default)]
    literal: bool,
    context: Option<usize>,
    limit: Option<usize>,
}

fn walker(root: &Path, guard: &Guard) -> WalkBuilder {
    let guard = guard.clone();
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .require_git(false)
        .filter_entry(move |e| {
            e.file_name() != ".git" && guard.allows_entry(e.path(), e.metadata().ok().as_ref())
        });
    builder
}

/// A path as the model writes one, with `/` between its parts on every
/// system.
fn slashed(path: &Path) -> String {
    let shown = path.display().to_string();
    if cfg!(windows) {
        shown.replace('\\', "/")
    } else {
        shown
    }
}

pub fn grep(cwd: &Path, guard: &Guard, input: &Value) -> ToolResult {
    let a: GrepArgs = args(input)?;
    let root = resolve(cwd, a.path.as_deref().unwrap_or("."));
    let pattern = if a.literal {
        regex::escape(&a.pattern)
    } else {
        a.pattern.clone()
    };
    let re = RegexBuilder::new(&pattern)
        .case_insensitive(a.ignore_case)
        .build()
        .map_err(|e| format!("bad pattern: {e}"))?;
    let glob = a
        .glob
        .as_deref()
        .map(|g| globset::Glob::new(g).map(|g| g.compile_matcher()))
        .transpose()
        .map_err(|e| format!("bad glob: {e}"))?;
    let limit = a.limit.unwrap_or(GREP_LIMIT).max(1);
    let context = a.context.unwrap_or(0);
    let mut out = String::new();
    let mut matches = 0;
    let mut more = false;
    let single = root.is_file();
    'files: for entry in walker(&root, guard).build().filter_map(Result::ok) {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let shown = if single {
            a.path.clone().unwrap_or_default()
        } else {
            slashed(entry.path().strip_prefix(&root).unwrap_or(entry.path()))
        };
        if let Some(glob) = &glob
            && !glob.is_match(&shown)
            && !entry.path().file_name().is_some_and(|n| glob.is_match(n))
        {
            continue;
        }
        let Ok(bytes) = std::fs::read(entry.path()) else {
            continue;
        };
        if bytes.iter().take(8192).any(|b| *b == 0) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text.lines().collect();
        let mut last_printed = 0;
        for (n, line) in lines.iter().enumerate() {
            if !re.is_match(line) {
                continue;
            }
            if matches == limit {
                more = true;
                break 'files;
            }
            matches += 1;
            let from = n.saturating_sub(context).max(last_printed);
            let to = (n + context).min(lines.len() - 1);
            for (i, text) in lines.iter().enumerate().take(to + 1).skip(from) {
                let mark = if i == n { ':' } else { '-' };
                let _ = writeln!(out, "{shown}{mark}{}{mark} {}", i + 1, clip(text));
            }
            last_printed = to + 1;
        }
    }
    if matches == 0 {
        return Ok("No matches found".to_owned());
    }
    let (mut out, cut) = head(&out);
    if more {
        let _ = write!(
            out,
            "\n[{limit} matches limit reached. Use limit={} for more, or refine the pattern]",
            limit * 2
        );
    }
    if cut {
        out.push_str("\n[50KB limit reached]");
    }
    Ok(out)
}

fn clip(line: &str) -> String {
    if line.chars().count() <= GREP_LINE_CHARS {
        return line.to_owned();
    }
    let mut s: String = line.chars().take(GREP_LINE_CHARS).collect();
    s.push_str("... [line truncated]");
    s
}

#[derive(Deserialize)]
struct FindArgs {
    pattern: String,
    path: Option<String>,
    limit: Option<usize>,
}

pub fn find(cwd: &Path, guard: &Guard, input: &Value) -> ToolResult {
    let a: FindArgs = args(input)?;
    let root = resolve(cwd, a.path.as_deref().unwrap_or("."));
    let by_path = a.pattern.contains('/');
    let glob = globset::GlobBuilder::new(&a.pattern)
        .literal_separator(by_path)
        .build()
        .map_err(|e| format!("bad glob: {e}"))?
        .compile_matcher();
    let limit = a.limit.unwrap_or(FIND_LIMIT).max(1);
    let mut found = Vec::new();
    let mut more = false;
    for entry in walker(&root, guard).build().filter_map(Result::ok) {
        let Ok(rel) = entry.path().strip_prefix(&root) else {
            continue;
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let hit = if by_path {
            glob.is_match(rel)
        } else {
            entry.file_name().to_str().is_some_and(|n| glob.is_match(n))
        };
        if !hit {
            continue;
        }
        if found.len() == limit {
            more = true;
            break;
        }
        let mut shown = slashed(rel);
        if entry.file_type().is_some_and(|t| t.is_dir()) {
            shown.push('/');
        }
        found.push(shown);
    }
    if found.is_empty() {
        return Ok("No files found matching pattern".to_owned());
    }
    found.sort();
    let (mut out, cut) = head(&found.join("\n"));
    if more {
        let _ = write!(
            out,
            "\n[{limit} results limit reached. Use limit={} for more, or refine the pattern]",
            limit * 2
        );
    }
    if cut {
        out.push_str("\n[50KB limit reached]");
    }
    Ok(out)
}

#[derive(Deserialize)]
struct LsArgs {
    path: Option<String>,
    limit: Option<usize>,
}

pub fn ls(cwd: &Path, input: &Value) -> ToolResult {
    let a: LsArgs = args(input)?;
    let shown = a.path.as_deref().unwrap_or(".");
    let dir = resolve(cwd, shown);
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{shown}: {e}"))?
        .filter_map(Result::ok)
        .map(|e| {
            let mut name = e.file_name().to_string_lossy().into_owned();
            if e.path().is_dir() {
                name.push('/');
            }
            name
        })
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    if names.is_empty() {
        return Ok("(empty directory)".to_owned());
    }
    let limit = a.limit.unwrap_or(LS_LIMIT).max(1);
    let more = names.len() > limit;
    names.truncate(limit);
    let (mut out, _) = head(&names.join("\n"));
    if more {
        let _ = write!(
            out,
            "\n[{limit} entries limit reached. Use limit={} for more]",
            limit * 2
        );
    }
    Ok(out)
}

#[derive(Deserialize)]
struct EditArgs {
    path: String,
    edits: Vec<Replacement>,
}

#[derive(Deserialize)]
struct Replacement {
    old_text: String,
    new_text: String,
}

pub fn edit(cwd: &Path, input: &Value) -> ToolResult {
    let a: EditArgs = args(input)?;
    if a.edits.is_empty() {
        return Err("edits is empty".to_owned());
    }
    let path = resolve(cwd, &a.path);
    let original = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", a.path))?;
    let mut spans = Vec::new();
    for (n, e) in a.edits.iter().enumerate() {
        if e.old_text.is_empty() {
            return Err(format!("edit {} has an empty old_text", n + 1));
        }
        let mut at = original.match_indices(&e.old_text).map(|(i, _)| i);
        let (Some(start), None) = (at.next(), at.next()) else {
            let count = original.matches(&e.old_text).count();
            return Err(if count == 0 {
                format!(
                    "edit {} found no match for its old_text in {}. It must match the file exactly, whitespace included",
                    n + 1,
                    a.path
                )
            } else {
                format!(
                    "edit {} matches {count} places in {}. Add surrounding lines to old_text so it matches one",
                    n + 1,
                    a.path
                )
            });
        };
        spans.push((start, start + e.old_text.len(), e.new_text.as_str()));
    }
    spans.sort_by_key(|s| s.0);
    if spans.windows(2).any(|w| w[0].1 > w[1].0) {
        return Err("two edits overlap. Merge them into one".to_owned());
    }
    let mut out = String::with_capacity(original.len());
    let mut at = 0;
    for (start, end, new) in spans {
        out.push_str(&original[at..start]);
        out.push_str(new);
        at = end;
    }
    out.push_str(&original[at..]);
    std::fs::write(&path, out).map_err(|e| format!("{}: {e}", a.path))?;
    Ok(format!(
        "Edited {}: {} replacement(s)",
        a.path,
        a.edits.len()
    ))
}

#[derive(Deserialize)]
struct WriteArgs {
    path: String,
    content: String,
}

pub fn write(cwd: &Path, input: &Value) -> ToolResult {
    let a: WriteArgs = args(input)?;
    let path = resolve(cwd, &a.path);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", a.path))?;
    }
    std::fs::write(&path, &a.content).map_err(|e| format!("{}: {e}", a.path))?;
    Ok(format!("Wrote {} bytes to {}", a.content.len(), a.path))
}

/// How much of a change an approval shows, so a long file does not bury the
/// question.
const SHOWN_CHARS: usize = 2000;
const SHOWN_LINES: usize = 20;

/// What the user is shown when asked to allow an `edit` or a `write`: the
/// file it would really touch, and the change itself, cut short.
pub fn describe_change(cwd: &Path, name: &str, input: &Value) -> String {
    let path = real_path(&resolve(cwd, &path_of(input)));
    let mut out = format!("{name} {}", path.display());
    let text = |key: &str| input.get(key).and_then(Value::as_str);
    if name == "write" {
        let content = text("content").unwrap_or_default();
        let state = if path.exists() {
            "replaces the file"
        } else {
            "creates the file"
        };
        let _ = write!(out, " ({} bytes, {state})", content.len());
        diff_lines(&mut out, "+", content);
    } else {
        let edits = input
            .get("edits")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        for edit in edits {
            let side = |key| edit.get(key).and_then(Value::as_str).unwrap_or_default();
            out.push_str("\n@@");
            diff_lines(&mut out, "-", side("old_text"));
            diff_lines(&mut out, "+", side("new_text"));
        }
    }
    if out.chars().count() > SHOWN_CHARS {
        out = out.chars().take(SHOWN_CHARS).collect();
        out.push_str("\n[cut]");
    }
    out
}

fn diff_lines(out: &mut String, mark: &str, text: &str) {
    for line in text.lines().take(SHOWN_LINES) {
        let _ = write!(out, "\n{mark} {line}");
    }
    if text.lines().count() > SHOWN_LINES {
        let _ = write!(out, "\n{mark} [more lines]");
    }
}

/// The path the call names, for the file-change item and the approval.
pub fn path_of(input: &Value) -> String {
    input
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/a.rs"), "fn a() {}\nfn needle() {}\n").unwrap();
        std::fs::write(dir.path().join("b.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(dir.path().join(".gitignore"), "ignored.txt\n").unwrap();
        std::fs::write(dir.path().join("ignored.txt"), "needle\n").unwrap();
        dir
    }

    #[test]
    fn read_pages_with_offset_and_limit_and_says_where_to_continue() {
        let dir = tree();
        let out = read(
            dir.path(),
            &json!({"path": "b.txt", "offset": 2, "limit": 1}),
        )
        .unwrap();
        assert!(out.starts_with("two\n"), "{out}");
        assert!(out.contains("offset=3"), "{out}");
        assert!(read(dir.path(), &json!({"path": "nope"})).is_err());
    }

    #[test]
    fn grep_finds_lines_and_respects_gitignore() {
        let dir = tree();
        let out = grep(dir.path(), &Guard::default(), &json!({"pattern": "needle"})).unwrap();
        assert!(out.contains("src/a.rs:2: fn needle() {}"), "{out}");
        assert!(!out.contains("ignored.txt"), "{out}");
        let none = grep(dir.path(), &Guard::default(), &json!({"pattern": "zzz"})).unwrap();
        assert_eq!(none, "No matches found");
    }

    #[test]
    fn find_matches_names_and_paths_and_ls_lists_a_folder() {
        let dir = tree();
        let found = find(dir.path(), &Guard::default(), &json!({"pattern": "*.rs"})).unwrap();
        assert_eq!(found, "src/a.rs");
        let found = find(dir.path(), &Guard::default(), &json!({"pattern": "src/*"})).unwrap();
        assert_eq!(found, "src/a.rs");
        let listing = ls(dir.path(), &json!({})).unwrap();
        assert!(
            listing.contains("src/") && listing.contains("b.txt"),
            "{listing}"
        );
    }

    #[test]
    fn edit_replaces_one_exact_match_and_refuses_an_ambiguous_one() {
        let dir = tree();
        let ok = edit(
            dir.path(),
            &json!({"path": "b.txt", "edits": [{"old_text": "two", "new_text": "2"}]}),
        );
        assert!(ok.is_ok());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("b.txt")).unwrap(),
            "one\n2\nthree\n"
        );
        std::fs::write(dir.path().join("d.txt"), "x x").unwrap();
        let err = edit(
            dir.path(),
            &json!({"path": "d.txt", "edits": [{"old_text": "x", "new_text": "y"}]}),
        )
        .unwrap_err();
        assert!(err.contains("2 places"), "{err}");
    }

    #[test]
    fn write_creates_folders() {
        let dir = tree();
        write(
            dir.path(),
            &json!({"path": "new/dir/f.txt", "content": "hi"}),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("new/dir/f.txt")).unwrap(),
            "hi"
        );
    }

    #[test]
    fn output_is_capped_at_the_head_for_reads_and_the_tail_for_commands() {
        let long = "line\n".repeat(3000);
        let (h, cut) = head(&long);
        assert!(cut && h.lines().count() <= MAX_LINES);
        let (t, cut) = tail(&long);
        assert!(cut && t.lines().count() <= MAX_LINES);
    }
}
