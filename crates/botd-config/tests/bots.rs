//! Bot files, souls and the one write of chief.

mod common;

use std::fs;

use botd_config::bots::{self, MAX_SOUL_CHARS, Soul};
use botd_config::{Location, XdgPaths};
use common::paths_in;
use uuid::Uuid;

const ID: &str = "0198f2a4-7c3e-7d10-8a52-3b6f9e41c0d7";

fn bots_dir(paths: &XdgPaths) -> std::path::PathBuf {
    paths.path(Location::Bots)
}

fn write(paths: &XdgPaths, file: &str, text: &str) {
    let path = bots_dir(paths).join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn a_start_with_no_bots_directory_writes_chief_and_its_soul() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    assert!(bots::write_chief(&paths, ID).unwrap());

    let loaded = bots::load(&paths).unwrap();
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    let [chief] = loaded.bots.as_slice() else {
        panic!("one bot expected: {loaded:?}")
    };
    assert_eq!(chief.name.as_str(), "chief");
    assert_eq!(
        chief.file.id.as_ref().map(botd_config::value::Uuid::as_str),
        Some(ID)
    );
    assert!(chief.file.instructions.contains("You are chief"));
    assert!(matches!(chief.soul.read(), Soul::Text(t) if t == bots::CHIEF_SOUL));
    let leftovers: Vec<_> = fs::read_dir(paths.path(Location::Bots).parent().unwrap())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn chief_is_never_written_again_whatever_the_user_did() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    assert!(bots::write_chief(&paths, ID).unwrap());

    fs::remove_file(bots_dir(&paths).join("chief.toml")).unwrap();
    fs::write(bots_dir(&paths).join("chief.soul.md"), "mine").unwrap();
    assert!(!bots::write_chief(&paths, ID).unwrap());
    assert!(!bots_dir(&paths).join("chief.toml").exists());
    assert_eq!(
        fs::read_to_string(bots_dir(&paths).join("chief.soul.md")).unwrap(),
        "mine"
    );

    // An empty directory the user made counts as present.
    fs::remove_dir_all(bots_dir(&paths)).unwrap();
    fs::create_dir(bots_dir(&paths)).unwrap();
    assert!(!bots::write_chief(&paths, ID).unwrap());
    assert_eq!(bots::load(&paths).unwrap().bots.len(), 0);
}

#[test]
fn a_bad_bot_file_is_reported_and_the_others_still_load() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write(&paths, "writer.toml", "instructions = \"You write.\"\n");
    write(&paths, "broken.toml", "description = \"no instructions\"\n");
    write(&paths, "Not-A-Name.toml", "instructions = \"x\"\n");
    write(&paths, "notes.md", "not a bot\n");

    let loaded = bots::load(&paths).unwrap();
    let names: Vec<_> = loaded.bots.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["writer"]);
    let mut bad: Vec<_> = loaded
        .problems
        .iter()
        .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    bad.sort();
    assert_eq!(bad, ["Not-A-Name.toml", "broken.toml"]);
    // A file with a usable name says which bot it would have declared, so
    // that bot is kept as it was. A file with no usable name stands for none.
    let stands_for = |file: &str| {
        loaded
            .problems
            .iter()
            .find(|p| p.path.file_name().unwrap() == file)
            .unwrap()
            .name
            .as_ref()
            .map(|n| n.as_str().to_owned())
    };
    assert_eq!(stands_for("broken.toml").as_deref(), Some("broken"));
    assert_eq!(stands_for("Not-A-Name.toml"), None);
}

#[test]
fn a_bot_without_an_id_gets_the_one_its_name_makes() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write(&paths, "writer.toml", "instructions = \"x\"\n");
    write(
        &paths,
        "scout.toml",
        &format!("id = \"{ID}\"\ninstructions = \"x\"\n"),
    );
    let loaded = bots::load(&paths).unwrap();
    let id_of = |name: &str| {
        loaded
            .bots
            .iter()
            .find(|b| b.name.as_str() == name)
            .unwrap()
            .id
    };
    assert_eq!(id_of("scout"), ID.parse::<Uuid>().unwrap());
    let writer = botd_config::value::Name::new("writer").unwrap();
    assert_eq!(id_of("writer"), bots::bot_id(&writer, None));
    assert_ne!(id_of("writer"), id_of("scout"));
}

#[test]
fn two_files_with_one_id_are_one_bot_and_the_second_is_refused_naming_both() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let body = format!("id = \"{ID}\"\ninstructions = \"x\"\n");
    write(&paths, "alpha.toml", &body);
    write(&paths, "beta.toml", &body);

    let loaded = bots::load(&paths).unwrap();
    let names: Vec<_> = loaded.bots.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["alpha"], "the first file by name wins, every time");
    let [problem] = loaded.problems.as_slice() else {
        panic!("one problem expected: {:?}", loaded.problems)
    };
    assert!(problem.path.ends_with("beta.toml"), "{problem:?}");
    assert_eq!(
        problem.name.as_ref().map(botd_config::value::Name::as_str),
        Some("beta")
    );
    assert!(problem.reason.contains("alpha.toml"), "{}", problem.reason);
    assert!(problem.reason.contains(ID), "{}", problem.reason);
}

#[test]
fn a_file_may_not_take_the_id_another_files_name_makes() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let derived = bots::bot_id(&botd_config::value::Name::new("alpha").unwrap(), None);
    write(&paths, "alpha.toml", "instructions = \"x\"\n");
    write(
        &paths,
        "zed.toml",
        &format!("id = \"{derived}\"\ninstructions = \"x\"\n"),
    );
    let loaded = bots::load(&paths).unwrap();
    assert_eq!(loaded.bots.len(), 1);
    assert!(loaded.problems[0].path.ends_with("zed.toml"));
}

#[test]
fn a_soul_path_must_stay_inside_the_configuration_directory() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write(
        &paths,
        "up.toml",
        "instructions = \"x\"\nsoul = \"../secret.md\"\n",
    );
    write(
        &paths,
        "abs.toml",
        "instructions = \"x\"\nsoul = \"/etc/passwd\"\n",
    );
    write(
        &paths,
        "in.toml",
        "instructions = \"x\"\nsoul = \"souls/in.md\"\n",
    );
    let loaded = bots::load(&paths).unwrap();
    let names: Vec<_> = loaded.bots.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["in"]);
    let mut refused: Vec<_> = loaded
        .problems
        .iter()
        .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    refused.sort();
    assert_eq!(refused, ["abs.toml", "up.toml"]);
    assert!(
        loaded.problems[0].reason.contains("inside"),
        "{:?}",
        loaded.problems
    );
}

#[test]
fn a_directory_that_cannot_be_listed_is_a_problem_not_no_bots() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    // A file where the directory should be: not "missing", and not listable.
    let dir = bots_dir(&paths);
    fs::create_dir_all(dir.parent().unwrap()).unwrap();
    fs::write(&dir, "not a directory").unwrap();
    let problem = bots::load(&paths).unwrap_err();
    assert_eq!(problem.path, dir);
    assert!(problem.name.is_none());
}

#[test]
fn a_crashed_first_start_leaves_nothing_behind_for_the_next() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let parent = bots_dir(&paths).parent().unwrap().to_owned();
    // Another process's staging directory, and a stray file in it.
    let stale = parent.join("bots.tmp-424242");
    fs::create_dir_all(&stale).unwrap();
    fs::write(stale.join("chief.toml"), "half").unwrap();

    assert!(bots::write_chief(&paths, ID).unwrap());
    assert!(
        !stale.exists(),
        "the crashed start's staging directory stays"
    );
    assert_eq!(bots::load(&paths).unwrap().bots.len(), 1);

    // It is cleaned up when bots/ is already there, too.
    fs::create_dir_all(&stale).unwrap();
    assert!(!bots::write_chief(&paths, ID).unwrap());
    assert!(!stale.exists());
}

#[test]
fn a_bot_id_must_be_a_lowercase_uuid() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write(&paths, "a.toml", "id = \"nope\"\ninstructions = \"x\"\n");
    let loaded = bots::load(&paths).unwrap();
    assert_eq!(loaded.bots.len(), 0);
    assert!(
        loaded.problems[0].reason.contains("UUID"),
        "{:?}",
        loaded.problems
    );
}

#[test]
fn a_missing_default_soul_is_no_soul_and_a_missing_named_soul_is_an_error() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write(&paths, "plain.toml", "instructions = \"x\"\n");
    write(
        &paths,
        "named.toml",
        "instructions = \"x\"\nsoul = \"souls/plain.md\"\n",
    );
    write(&paths, "none.toml", "instructions = \"x\"\nsoul = \"\"\n");
    write(&paths, "none.soul.md", "ignored because the key is empty");

    let loaded = bots::load(&paths).unwrap();
    let soul = |name: &str| {
        loaded
            .bots
            .iter()
            .find(|b| b.name.as_str() == name)
            .unwrap()
            .soul
            .read()
    };
    assert_eq!(soul("plain"), Soul::None);
    assert_eq!(soul("none"), Soul::None);
    let Soul::Refused(reason) = soul("named") else {
        panic!("a named soul that is missing must be refused")
    };
    assert!(reason.contains("souls/plain.md"), "{reason}");

    let shared = paths.path(Location::ConfigFile);
    let shared = shared.parent().unwrap().join("souls/plain.md");
    fs::create_dir_all(shared.parent().unwrap()).unwrap();
    fs::write(&shared, "plain and dry").unwrap();
    assert_eq!(soul("named"), Soul::Text("plain and dry".to_owned()));
}

#[test]
fn a_soul_over_the_limit_is_refused_by_name_and_never_cut() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write(&paths, "big.toml", "instructions = \"x\"\n");
    write(&paths, "big.soul.md", &"a".repeat(MAX_SOUL_CHARS));
    let loaded = bots::load(&paths).unwrap();
    assert!(matches!(loaded.bots[0].soul.read(), Soul::Text(t) if t.len() == MAX_SOUL_CHARS));

    write(&paths, "big.soul.md", &"a".repeat(MAX_SOUL_CHARS + 1));
    let Soul::Refused(reason) = loaded.bots[0].soul.read() else {
        panic!("a soul over the limit must be refused")
    };
    assert!(reason.contains("big.soul.md"), "{reason}");
}

/// The docs show the files botd writes. They must not drift from the code.
#[test]
fn the_docs_show_the_files_chief_is_written_with() {
    let docs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    let souls = fs::read_to_string(docs.join("souls.md")).unwrap();
    let soul = bots::CHIEF_SOUL.trim_end();
    assert!(
        souls.contains(soul),
        "docs/souls.md does not show chief's soul"
    );

    let configuration = fs::read_to_string(docs.join("configuration.md")).unwrap();
    let file = bots::chief_file("<id>");
    for line in file.lines() {
        assert!(
            configuration.contains(line) || line.starts_with("id = "),
            "docs/configuration.md does not show chief's file line: {line}"
        );
    }
}

fn access_of<'a>(loaded: &'a bots::Bots, name: &str) -> &'a botd_config::schema::Access {
    &loaded
        .bots
        .iter()
        .find(|b| b.name.as_str() == name)
        .unwrap_or_else(|| panic!("no bot {name}: {loaded:?}"))
        .access
}

#[test]
fn a_bot_with_no_access_table_reaches_no_other_bot() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write(&paths, "plain.toml", "instructions = \"x\"\n");
    let loaded = bots::load(&paths).unwrap();
    let access = access_of(&loaded, "plain");
    assert_eq!(access.reports_to.as_str(), "");
    assert_eq!(access.talk_to, []);
    assert_eq!(
        access.delegate_to,
        [],
        "a bot hands a task to no one until its file says so"
    );
    assert!(access.escalate);
    assert_eq!(access.oversee.as_str(), "none");
    assert_eq!(access.create_bots.as_str(), "no");
    assert_eq!(access.ask_before, []);
}

#[test]
fn an_access_table_is_read_and_checked() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write(
        &paths,
        "writer.toml",
        "instructions = \"x\"\n[access]\nreports_to = \"chief\"\ntalk_to = [\"peers\", \"editor\"]\n\
         create_bots = \"ask\"\nask_before = [\"message_bot\", \"create_bot\"]\n",
    );
    write(&paths, "chief.toml", "instructions = \"x\"\n");
    write(
        &paths,
        "bad.toml",
        "instructions = \"x\"\n[access]\nask_before = [\"rm_rf\"]\n",
    );
    write(
        &paths,
        "worse.toml",
        "instructions = \"x\"\n[access]\ntalk_to = [\"support@acme\"]\n",
    );
    let loaded = bots::load(&paths).unwrap();
    let access = access_of(&loaded, "writer");
    assert_eq!(access.reports_to.as_str(), "chief");
    assert_eq!(access.talk_to.len(), 2);
    assert_eq!(access.create_bots.as_str(), "ask");
    assert_eq!(
        access
            .ask_before
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>(),
        ["message_bot", "create_bot"]
    );
    let reasons: Vec<_> = loaded
        .problems
        .iter()
        .map(|p| {
            (
                p.name.as_ref().map(botd_config::value::Name::as_str),
                p.reason.as_str(),
            )
        })
        .collect();
    assert!(
        reasons
            .iter()
            .any(|(n, r)| *n == Some("bad") && r.contains("rm_rf")),
        "{reasons:?}"
    );
    assert!(
        reasons
            .iter()
            .any(|(n, r)| *n == Some("worse") && r.contains("support@acme")),
        "an address on another daemon is not a name yet: {reasons:?}"
    );
}

#[test]
fn a_reporting_line_that_names_no_bot_or_closes_a_loop_makes_the_file_unusable() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let reporting = |to: &str| format!("instructions = \"x\"\n[access]\nreports_to = \"{to}\"\n");
    write(&paths, "lost.toml", &reporting("nobody"));
    write(&paths, "a.toml", &reporting("b"));
    write(&paths, "b.toml", &reporting("c"));
    write(&paths, "c.toml", &reporting("a"));
    write(&paths, "below.toml", &reporting("a"));
    write(&paths, "me.toml", &reporting("me"));
    write(&paths, "root.toml", "instructions = \"x\"\n");
    write(&paths, "leaf.toml", &reporting("root"));
    let loaded = bots::load(&paths).unwrap();
    let usable: Vec<_> = loaded.bots.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(usable, ["below", "leaf", "root"]);
    let why = |name: &str| {
        loaded
            .problems
            .iter()
            .find(|p| p.name.as_ref().is_some_and(|n| n.as_str() == name))
            .unwrap_or_else(|| panic!("{name} has no problem: {:?}", loaded.problems))
            .reason
            .clone()
    };
    assert!(why("lost").contains("`nobody`"), "{}", why("lost"));
    assert!(why("a").contains("loop"), "{}", why("a"));
    assert!(why("b").contains("loop") && why("c").contains("loop"));
    assert!(why("me").contains("`me` reports to `me`"), "{}", why("me"));
}

#[test]
fn a_manager_whose_file_does_not_load_is_still_a_manager() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    write(&paths, "boss.toml", "instructions = [\n");
    write(
        &paths,
        "worker.toml",
        "instructions = \"x\"\n[access]\nreports_to = \"boss\"\n",
    );
    let loaded = bots::load(&paths).unwrap();
    assert_eq!(loaded.bots.len(), 1, "{loaded:?}");
    assert_eq!(loaded.problems.len(), 1, "{loaded:?}");
}

#[test]
fn a_group_name_is_not_a_bot_name() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    let reserved = ["manager", "reports", "team", "peers", "all", "self"];
    for group in reserved {
        write(&paths, &format!("{group}.toml"), "instructions = \"x\"\n");
    }
    let loaded = bots::load(&paths).unwrap();
    assert!(loaded.bots.is_empty(), "{loaded:?}");
    assert_eq!(loaded.problems.len(), reserved.len());
}

#[test]
fn keys_nothing_enforces_yet_are_refused_rather_than_read_and_ignored() {
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    for (name, table) in [
        ("sessions", "sessions = \"start\"\n"),
        ("manages", "sessions = \"manage\"\n"),
        ("starts", "ask_before = [\"start_session\"]\n"),
        ("configure", "configure = [\"self\"]\n"),
        ("soul", "soul = \"locked\"\n"),
        ("skills", "skills = \"locked\"\n"),
        ("send", "ask_before = [\"send\"]\n"),
        ("run_script", "ask_before = [\"run_script\"]\n"),
    ] {
        write(
            &paths,
            &format!("{name}.toml"),
            &format!("instructions = \"x\"\n[access]\n{table}"),
        );
    }
    write(
        &paths,
        "profiled.toml",
        "instructions = \"x\"\n[access]\nask_before = [\"message_bot\"]\n",
    );
    let loaded = bots::load(&paths).unwrap();
    let usable: Vec<_> = loaded.bots.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(
        usable,
        [
            "configure",
            "manages",
            "profiled",
            "sessions",
            "soul",
            "starts"
        ],
        "{loaded:?}"
    );
    assert_eq!(loaded.problems.len(), 3, "{loaded:?}");
}

#[test]
fn a_target_is_a_group_or_a_name_and_never_self() {
    use botd_config::value::{Group, Scalar, Target};
    assert_eq!(Target::parse_str("team"), Ok(Target::Group(Group::Team)));
    assert!(matches!(Target::parse_str("scout"), Ok(Target::Bot(n)) if n.as_str() == "scout"));
    assert!(Target::parse_str("self").unwrap_err().contains("itself"));
    assert!(Target::parse_str("Scout").is_err());
    assert!(Target::parse_str("support@acme").is_err());
}

#[test]
fn the_tree_answers_who_reports_to_whom_and_cuts_loops() {
    let tree = bots::Tree::new([
        ("root", None),
        ("a", Some("root")),
        ("b", Some("root")),
        ("a1", Some("a")),
        ("x", Some("y")),
        ("y", Some("x")),
        ("lone", None),
    ]);
    assert_eq!(tree.manager_of("a1"), Some("a"));
    assert_eq!(tree.manager_of("root"), None);
    assert_eq!(tree.reports_of("root").collect::<Vec<_>>(), ["a", "b"]);
    assert_eq!(
        tree.below("root").into_iter().collect::<Vec<_>>(),
        ["a", "a1", "b"]
    );
    assert_eq!(tree.peers_of("a").collect::<Vec<_>>(), ["b"]);
    assert_eq!(tree.peers_of("root").collect::<Vec<_>>(), ["lone"]);
    assert_eq!(tree.loop_of("x"), Some(vec!["x", "y"]));
    assert_eq!(tree.loop_of("a1"), None);
    // A loop is cut where it returns, so `below` ends.
    assert_eq!(tree.below("x").into_iter().collect::<Vec<_>>(), ["y"]);
}

#[test]
fn a_written_bot_file_reads_back_as_the_document_it_was_made_from() {
    use botd_config::BotDocument;
    use std::path::Path;
    let text = "id = \"0198f2a4-7c3e-7d10-8a52-3b6f9e41c0d7\"\ndescription = \"d \\\"q\\\"\"\n\
                instructions = \"line one\\nsays \\\"hi\\\" \\\\ \\u0001\"\nmodel = \"claude/opus\"\n\
                permission_mode = \"auto\"\nmodel_options = { effort = \"high\", fast = true }\n\
                [access]\nreports_to = \"boss\"\ntalk_to = [\"peers\", \"ed\"]\ndelegate_to = []\n\
                escalate = false\noversee = \"team\"\ncreate_bots = \"ask\"\nask_before = [\"message_bot\"]\n";
    let path = Path::new("/c/botd/bots/x.toml");
    let document = BotDocument::parse(path, text).unwrap();
    let written = document.to_toml("Written by a test.\nTwo lines.");
    assert!(
        written.starts_with("# Written by a test.\n# Two lines.\n"),
        "{written}"
    );
    assert_eq!(BotDocument::parse(path, &written).unwrap(), document);
}

#[test]
fn contacts_are_private_unless_the_owner_opts_in() {
    use botd_config::value::ContactMode;
    let home = tempfile::tempdir().unwrap();
    let paths = paths_in(home.path());
    assert!(bots::write_chief(&paths, ID).unwrap());
    write(&paths, "old.toml", "instructions = 'existing'");
    write(
        &paths,
        "shown.toml",
        "instructions = 'shown'\ncontact = 'public'",
    );
    write(
        &paths,
        "bad.toml",
        "instructions = 'bad'\ncontact = 'unknown'",
    );
    let loaded = bots::load(&paths).unwrap();
    assert_eq!(loaded.bots.len(), 3);
    assert_eq!(loaded.problems.len(), 1);
    for bot in loaded.bots {
        let expected = if bot.name.as_str() == "shown" {
            ContactMode::Public
        } else {
            ContactMode::Private
        };
        assert_eq!(bot.file.contact, expected);
        let path = bots_dir(&paths).join(format!("{}.toml", bot.name.as_str()));
        let doc =
            botd_config::BotDocument::parse(&path, &fs::read_to_string(&path).unwrap()).unwrap();
        let again = botd_config::BotDocument::parse(&path, &doc.to_toml("")).unwrap();
        assert_eq!(again.file.contact, expected);
    }
}

#[test]
fn avatar_settings_are_optional_and_confined() {
    let path = std::path::Path::new("chief.toml");
    let parse =
        |extra: &str| botd_config::BotDocument::parse(path, &format!("instructions='ok'\n{extra}"));
    let old = parse("").unwrap();
    assert!(old.file.avatar.is_none() && old.file.avatar_still.is_none());
    assert!(!old.to_toml("").contains("avatar"));
    for extra in [
        "avatar='blink'",
        "avatar='bounce'",
        "avatar_still='avatars/chef-1.png'",
        "avatar='orbit'\navatar_still='avatars/poster.png'",
    ] {
        let doc = parse(extra).unwrap();
        assert_eq!(
            botd_config::BotDocument::parse(path, &doc.to_toml("")).unwrap(),
            doc
        );
    }
    assert!(parse("avatar='script'").is_err());
    for name in [
        "https://example.invalid/a.png",
        "avatars/../x.png",
        "avatars/.png",
        "avatars/a.svg",
        "/avatars/a.png",
        "avatars/x.png?secret",
        "avatars/a/b.png",
        "avatars/anim.gif",
        "avatars/a.PNG",
        "avatars/x.png.exe",
        &format!("avatars/{}.png", "x".repeat(65)),
    ] {
        assert!(parse(&format!("avatar_still='{name}'")).is_err());
    }
}

#[test]
fn internal_grants_are_uuids_and_default_to_nobody() {
    let path = std::path::Path::new("worker.toml");
    let parse = |s: &str| {
        botd_config::BotDocument::parse(
            path,
            &format!("instructions='work'\ncontact='internal'\n{s}"),
        )
    };
    assert_eq!(parse("").unwrap().file.internal_senders.len(), 0);
    for invalid in ["all", "manager", "chief", "chief@office", ""] {
        assert!(parse(&format!("internal_senders=['{invalid}']")).is_err());
    }
    let doc = parse("internal_senders=['0198f2a4-7c3e-7d10-8a52-3b6f9e41c0d7']").unwrap();
    assert_eq!(
        botd_config::BotDocument::parse(path, &doc.to_toml("")).unwrap(),
        doc
    );
}
