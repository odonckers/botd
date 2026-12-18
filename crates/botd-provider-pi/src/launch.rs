//! What pi is started with, decided from the thread: its command line, its
//! environment and the extension that hands it botd's tools.
//!
//! No credential is on the command line. The instance's keys and the tool
//! endpoint's token go in pi's environment, and the extension file holds
//! only a reference to the token's variable, so it holds no secret.

use std::ffi::OsString;
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use botd_provider::domain::{ToolKind, Tools};

/// The variable the tool endpoint's token is passed in. The extension's
/// header names it, and pi expands it when it connects.
pub const TOKEN_ENV: &str = "BOTD_TOOLS_TOKEN";

/// The name pi gives botd's tools: they are `mcp__botd__<tool>`.
const SERVER: &str = "botd";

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
///   tool of an extension or of pi's own MCP servers is offered.
/// - An extension can widen the tool set while it runs, so a thread that is
///   limited to some kinds of tool, or has botd's tools, loads none of the
///   user's extensions: only pi's MCP support, and the file botd wrote.
///   Without botd's tools pi's MCP support is off, because nothing would
///   offer its tools.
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
            args.extend(["-e", "builtin:mcp", "-e"].map(OsString::from));
            args.push(path.into());
            names.push(format!("mcp__{SERVER}__*"));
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

/// A folder of botd's own that holds the extension handing pi botd's tools,
/// readable by this user only. It is removed when this value is dropped.
pub struct ToolExtension {
    dir: PathBuf,
}

impl ToolExtension {
    /// Writes the extension that registers `url` as pi's MCP server `botd`,
    /// with the token read from [`TOKEN_ENV`].
    pub fn create(url: &str) -> io::Result<Self> {
        let dir = std::env::temp_dir().join(format!("botd-pi-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let this = Self { dir };
        let url = serde_json::to_string(url).map_err(io::Error::other)?;
        let source = format!(
            "export default function (pi) {{\n  pi.registerMcpServer({name}, {{\n    url: {url},\n    headers: {{ Authorization: \"Bearer ${{{TOKEN_ENV}}}\" }},\n    exposure: \"direct\",\n  }});\n}}\n",
            name = serde_json::json!(SERVER),
        );
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(this.path())?;
        io::Write::write_all(&mut file, source.as_bytes())?;
        Ok(this)
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join("botd-tools.mjs")
    }
}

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
    fn botds_tools_come_through_pis_mcp_support_and_the_extension_alone() {
        let args = argv(
            Path::new("/s"),
            &Tools::all(),
            true,
            Some(Path::new("/e.mjs")),
        );
        let args = strings(&args);
        assert!(args.contains(&"--no-extensions"));
        assert!(!args.contains(&"--no-mcp"));
        assert!(
            args.windows(4)
                .any(|w| w == ["-e", "builtin:mcp", "-e", "/e.mjs"])
        );
    }

    #[test]
    fn the_extension_holds_no_token_and_goes_with_its_folder() {
        let extension = ToolExtension::create("http://127.0.0.1:1/mcp").unwrap();
        let source = std::fs::read_to_string(extension.path()).unwrap();
        assert!(source.contains("http://127.0.0.1:1/mcp"));
        assert!(source.contains("${BOTD_TOOLS_TOKEN}"));
        let dir = extension.path().parent().unwrap().to_owned();
        drop(extension);
        assert!(!dir.exists());
    }
}
