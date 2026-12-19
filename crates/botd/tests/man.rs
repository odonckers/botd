//! The manual pages in `man/man1/` are generated from the command
//! definitions, one page for each command and subcommand, so they cannot
//! drift from what `bot`, `botd` and `botmemd` parse.
//!
//! Run with `BOTD_BLESS=1` to write them again.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use clap::Command;
use clap_mangen::Man;

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../man/man1")
}

#[test]
fn manual_pages_match_the_commands() {
    let pages = pages();
    let folder = folder();
    if std::env::var_os("BOTD_BLESS").is_some() {
        std::fs::create_dir_all(&folder).expect("make man/man1");
        for entry in std::fs::read_dir(&folder).expect("read man/man1") {
            std::fs::remove_file(entry.expect("list man/man1").path()).expect("remove a page");
        }
        for (name, page) in &pages {
            std::fs::write(folder.join(name), page).expect("write a page");
        }
        return;
    }
    let mut on_disk = BTreeMap::new();
    for entry in std::fs::read_dir(&folder).expect("read man/man1") {
        let path = entry.expect("list man/man1").path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        on_disk.insert(name, std::fs::read_to_string(&path).expect("read a page"));
    }
    let stale: Vec<_> = pages
        .keys()
        .chain(on_disk.keys())
        .filter(|name| pages.get(*name) != on_disk.get(*name))
        .collect();
    assert!(
        stale.is_empty(),
        "man/man1 differs from the commands in {stale:?}; run `BOTD_BLESS=1 cargo test -p botd --test man`"
    );
}

/// Every command a person can run has a page, and every page links its
/// parent, so `man bot` leads to all of them.
#[test]
fn every_command_has_a_page() {
    let pages = pages();
    for name in [
        "bot.1",
        "botd.1",
        "botmemd.1",
        "bot-config-set.1",
        "botd-service-install.1",
    ] {
        assert!(pages.contains_key(name), "no page {name}");
    }
    assert!(
        !pages.contains_key("botd-help.1"),
        "clap's own help command has no page"
    );
    assert!(pages["bot-config-set.1"].contains(".BR bot\\-config (1)"));
}

/// Every argument says what it is, so no page lists a bare name.
#[test]
fn every_argument_has_help() {
    let mut bare = Vec::new();
    for mut root in botd::cli::commands() {
        root.build();
        undocumented(&root, &mut bare);
    }
    assert!(
        bare.is_empty(),
        "these arguments have no doc comment: {bare:?}"
    );
}

fn undocumented(command: &Command, bare: &mut Vec<String>) {
    let name = command.get_display_name().unwrap_or(command.get_name());
    for arg in command.get_arguments().filter(|arg| !arg.is_hide_set()) {
        if arg.get_help().is_none() && arg.get_long_help().is_none() {
            bare.push(format!("{name} {}", arg.get_id()));
        }
    }
    for sub in command.get_subcommands().filter(|sub| !sub.is_hide_set()) {
        undocumented(sub, bare);
    }
}

/// Each page by its file name.
fn pages() -> BTreeMap<String, String> {
    let roots = botd::cli::commands().map(|command| command.disable_help_subcommand(true));
    let names: Vec<String> = roots.iter().map(|c| c.get_name().to_owned()).collect();
    let mut pages = BTreeMap::new();
    for mut root in roots {
        root.build();
        let others: Vec<&str> = names
            .iter()
            .map(String::as_str)
            .filter(|name| *name != root.get_name())
            .collect();
        pages.insert(format!("{}.1", root.get_name()), page(&root, &others, true));
        subpages(&root, &mut pages);
    }
    pages
}

/// The pages of a command's subcommands, each linking back to it.
fn subpages(command: &Command, pages: &mut BTreeMap<String, String>) {
    let parent = command.get_display_name().unwrap_or(command.get_name());
    for sub in command.get_subcommands().filter(|sub| !sub.is_hide_set()) {
        let name = sub.get_display_name().unwrap_or(sub.get_name());
        pages.insert(format!("{name}.1"), page(sub, &[parent], false));
        subpages(sub, pages);
    }
}

/// One page: clap's sections, the exit status on a top-level command's
/// page, and the pages and docs to read on. It carries no date and no
/// version, so a release changes no page; `--version` prints the version.
fn page(command: &Command, see_also: &[&str], top_level: bool) -> String {
    let name = command.get_display_name().unwrap_or(command.get_name());
    let man = Man::new(command.clone());
    let mut sections = Vec::new();
    man.render_name_section(&mut sections).unwrap();
    man.render_synopsis_section(&mut sections).unwrap();
    man.render_description_section(&mut sections).unwrap();
    if command.get_arguments().any(|arg| !arg.is_hide_set()) {
        man.render_options_section(&mut sections).unwrap();
    }
    if command.get_subcommands().any(|sub| !sub.is_hide_set()) {
        man.render_subcommands_section(&mut sections).unwrap();
    }
    // Each section clap renders starts with roff's two-line preamble. The
    // page needs it once, before the title.
    let sections = String::from_utf8(sections).unwrap();
    let preamble: Vec<&str> = sections.lines().take(2).collect();
    let mut page = format!(
        "{}\n.TH {name} 1 \"\" botd \"botd manual\"\n",
        preamble.join("\n")
    );
    for line in sections.lines().filter(|line| !preamble.contains(line)) {
        page.push_str(line);
        page.push('\n');
    }
    if top_level {
        page.push_str(&exit_status(name));
    }
    page.push_str(".SH \"SEE ALSO\"\n");
    let links: Vec<String> = see_also
        .iter()
        .map(|other| format!(".BR {} (1)", other.replace('-', "\\-")))
        .collect();
    page.push_str(&links.join(",\n"));
    page.push_str("\n.PP\nThe documentation at https://botd.sh.\n");
    page
}

fn exit_status(command: &str) -> String {
    use botd::exit;
    let mut codes = vec![
        (0, "Success."),
        (
            exit::FAILURE,
            "The command failed. It says why on standard error.",
        ),
        (
            exit::USAGE,
            "The command line is not one the command takes.",
        ),
        (
            exit::INVALID_CONFIG,
            "A configuration file or variable does not match the schema.",
        ),
    ];
    match command {
        "botd" => codes.push((
            exit::ALREADY_RUNNING,
            "Another botd holds the profile's lock.",
        )),
        "botmemd" => codes.push((
            exit::ALREADY_RUNNING,
            "Another botmemd answers on its socket.",
        )),
        _ => {}
    }
    let mut section = String::from(".SH \"EXIT STATUS\"\n");
    for (code, meaning) in codes {
        let _ = write!(section, ".TP\n{code}\n{meaning}\n");
    }
    section
}
