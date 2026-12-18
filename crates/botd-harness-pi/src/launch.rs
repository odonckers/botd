//! What pi is started with, decided from the thread: its command line, its
//! environment and the extension that hands it botd's tools.
//!
//! No credential is on the command line. The profile's keys go in pi's
//! environment. The tool endpoint's token does not: it goes in a file in the
//! extension's private folder, which the extension reads once and deletes, so
//! neither pi's environment nor a command pi runs can show it.

use std::ffi::OsString;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use botd_harness::domain::{ToolKind, Tools};

/// pi's built-in tools of each kind. pi has no web tool, so a thread that
/// may use the web gets nothing for it, and a thread that may only use the
/// web gets no built-in tool at all.
pub const fn tool_names(kind: ToolKind) -> &'static [&'static str] {
    match kind {
        ToolKind::Read => &["read", "grep", "find", "ls"],
        ToolKind::Edit => &["edit", "write"],
        ToolKind::Shell => &["bash"],
        ToolKind::Web => &[],
    }
}

/// pi's command line for a thread.
///
/// - `--session-dir` keeps the session where botd looks for it again.
/// - `--no-approve` keeps a project's own settings, extensions, skills and
///   MCP servers from loading unless botd trusts the project. pi's own
///   saved decision is never overridden to trust: a trusted project loads
///   its resources only where pi also trusts it.
/// - `--tools` is an allowlist of exactly the built-in tools of the kinds the
///   thread may use, and of botd's tools when the thread has them, so no
///   tool of an extension or of a pi MCP server is offered.
/// - An extension can widen the tool set while it runs, so a thread that is
///   limited to some kinds of tool, or has botd's tools, loads none of the
///   user's extensions, only the file botd wrote. That file speaks to botd's
///   endpoint itself, so pi's MCP support, which reads the user's and the
///   project's `mcp.json` and starts every server in them, is never loaded.
///   Without botd's tools it is off too, because nothing would offer its
///   tools.
pub fn argv(
    session_dir: &Path,
    tools: &Tools,
    trusted: bool,
    extension: Option<&Path>,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["--mode", "rpc", "--session-dir"]
        .map(OsString::from)
        .into();
    args.push(session_dir.into());
    if !trusted {
        args.push("--no-approve".into());
    }
    if !tools.is_all() || extension.is_some() {
        args.push("--no-extensions".into());
    }
    let mut names: Vec<String> = tools
        .iter()
        .flat_map(|kind| tool_names(kind).iter().map(|n| (*n).to_owned()))
        .collect();
    match extension {
        Some(path) => {
            args.push("-e".into());
            args.push(path.into());
            names.push(format!("{TOOL_PREFIX}*"));
        }
        None => args.push("--no-mcp".into()),
    }
    if names.is_empty() {
        args.push("--no-tools".into());
    } else {
        args.extend(["--tools".into(), names.join(",").into()]);
    }
    args
}

/// What the extension puts before the name of each of botd's tools.
pub const TOOL_PREFIX: &str = "mcp__botd__";

/// A folder of botd's own that holds the extension handing pi botd's tools,
/// readable by this user only. It is removed when this value is dropped.
pub struct ToolExtension {
    dir: PathBuf,
}

impl ToolExtension {
    /// Writes the extension that registers botd's tools from the endpoint at
    /// `url`, and the file holding `token`, which the extension deletes when
    /// it has read it.
    pub fn create(url: &str, token: &str) -> io::Result<Self> {
        let dir = std::env::temp_dir().join(format!("botd-pi-{}", uuid::Uuid::new_v4()));
        #[cfg_attr(windows, expect(unused_mut, reason = "only Unix sets a mode"))]
        let mut builder = std::fs::DirBuilder::new();
        // On Windows the temporary folder is in the user's profile, whose
        // access list already keeps other users out.
        #[cfg(unix)]
        builder.mode(0o700);
        builder.create(&dir)?;
        let this = Self { dir };
        let config = serde_json::json!({"url": url, "tokenFile": this.token_path()});
        let source = format!("const CONFIG = {config};\n{EXTENSION}");
        write_private(&this.path(), source.as_bytes())?;
        write_private(&this.token_path(), token.as_bytes())?;
        Ok(this)
    }

    fn token_path(&self) -> PathBuf {
        self.dir.join("token")
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join("botd-tools.mjs")
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(path)?;
    io::Write::write_all(&mut file, bytes)
}

/// The extension's code, which follows the `CONFIG` botd writes before it.
const EXTENSION: &str = include_str!("tools_extension.mjs");

impl Drop for ToolExtension {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[OsString]) -> Vec<&str> {
        args.iter().map(|a| a.to_str().unwrap()).collect()
    }

    fn kinds(kinds: impl IntoIterator<Item = ToolKind>) -> Tools {
        kinds.into_iter().collect()
    }

    #[test]
    fn every_kind_gets_the_allowlist_of_pis_built_in_tools() {
        let args = argv(Path::new("/s"), &Tools::all(), true, None);
        assert_eq!(
            strings(&args),
            [
                "--mode",
                "rpc",
                "--session-dir",
                "/s",
                "--no-mcp",
                "--tools",
                "read,grep,find,ls,edit,write,bash"
            ]
        );
    }

    #[test]
    fn an_untrusted_project_is_not_approved() {
        let args = argv(Path::new("/s"), &Tools::all(), false, None);
        assert!(strings(&args).contains(&"--no-approve"));
        assert!(!strings(&args).contains(&"--no-extensions"));
    }

    #[test]
    fn a_limit_names_only_its_tools_and_loads_no_extension() {
        let args = argv(Path::new("/s"), &kinds([ToolKind::Read]), true, None);
        assert!(strings(&args).contains(&"--no-extensions"));
        assert_eq!(strings(&args).last(), Some(&"read,grep,find,ls"));
    }

    #[test]
    fn a_thread_that_may_only_use_the_web_has_no_tool_but_botds() {
        let web = kinds([ToolKind::Web]);
        let none = argv(Path::new("/s"), &web, true, None);
        assert_eq!(strings(&none).last(), Some(&"--no-tools"));
        let with = argv(Path::new("/s"), &web, true, Some(Path::new("/e.mjs")));
        assert_eq!(strings(&with).last(), Some(&"mcp__botd__*"));
    }

    #[test]
    fn botds_tools_come_through_the_extension_alone_and_no_mcp_support_loads() {
        let args = argv(
            Path::new("/s"),
            &Tools::all(),
            true,
            Some(Path::new("/e.mjs")),
        );
        let args = strings(&args);
        assert!(args.contains(&"--no-extensions"));
        assert!(!args.iter().any(|a| a.contains("builtin")));
        assert!(args.windows(2).any(|w| w == ["-e", "/e.mjs"]));
        assert_eq!(args.iter().filter(|a| **a == "-e").count(), 1);
    }

    #[test]
    fn the_token_is_in_a_private_file_beside_the_extension_not_in_it() {
        let extension = ToolExtension::create("http://127.0.0.1:1/mcp", "tok-0123456").unwrap();
        let source = std::fs::read_to_string(extension.path()).unwrap();
        assert!(source.contains("http://127.0.0.1:1/mcp"));
        assert!(!source.contains("tok-0123456"));
        let token = extension.path().with_file_name("token");
        assert_eq!(std::fs::read_to_string(&token).unwrap(), "tok-0123456");
        // Windows keeps other users out with the profile's access list.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&token), 0o600);
            assert_eq!(mode(&extension.path()), 0o600);
            assert_eq!(mode(extension.path().parent().unwrap()), 0o700);
        }
        let dir = extension.path().parent().unwrap().to_owned();
        drop(extension);
        assert!(!dir.exists());
    }
}
