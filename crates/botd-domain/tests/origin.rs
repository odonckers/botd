//! Addresses and origins: what they accept, how they print and how they chain.

use botd_domain::{Address, BotName, DaemonName, Identity, MAX_CHAIN, Origin, Via};

fn identity() -> Identity {
    Identity::new(DaemonName::new("home-mac").unwrap(), "Owen")
}

fn bot(name: &str) -> Address {
    identity().bot(&BotName::new(name).unwrap()).unwrap()
}

fn owen() -> Address {
    identity().owner().clone()
}

#[test]
fn an_address_prints_and_parses_as_name_at_daemon() {
    let address: Address = "chief@home-mac".parse().unwrap();
    assert_eq!(address, bot("chief"));
    assert_eq!(address.to_string(), "chief@home-mac");
    assert_eq!(address.name(), "chief");
    assert_eq!(address.daemon_name().as_str(), "home-mac");
}

#[test]
fn an_address_refuses_what_is_not_a_name_at_a_daemon() {
    for bad in [
        "chief",
        "@home-mac",
        "chief@",
        "Chief@home-mac",
        "a@b@c",
        "chief@home mac",
        "a b@home-mac",
    ] {
        assert!(bad.parse::<Address>().is_err(), "{bad:?}");
    }
    assert!(format!("{}@h", "a".repeat(65)).parse::<Address>().is_err());
}

#[test]
fn a_bot_cannot_be_the_daemon_or_the_person_who_runs_it() {
    let refused = |name: &str| identity().bot(&BotName::new(name).unwrap()).is_err();
    assert!(refused("botd"));
    assert!(refused("owen"));
    assert!(!refused("owen2"));
    // An account with no name an address can have is `owner`, and no bot has that either.
    let nameless = Identity::new(DaemonName::new("home-mac").unwrap(), "");
    assert_eq!(nameless.owner().to_string(), "owner@home-mac");
    assert!(nameless.bot(&BotName::new("owner").unwrap()).is_err());
}

#[test]
fn a_host_name_or_a_configured_name_becomes_a_daemon_name() {
    for (host, name) in [
        ("Owens-MacBook-Pro.local", "owens-macbook-pro"),
        ("nas", "nas"),
        ("My Mac", "my-mac"),
        ("", "localhost"),
        (".local", "localhost"),
    ] {
        assert_eq!(DaemonName::from_host(host).as_str(), name, "{host:?}");
    }
    assert_eq!(DaemonName::tidied("Owen's Mac").as_str(), "owen-s-mac");
    assert_eq!(DaemonName::tidied("home.lan").as_str(), "home-lan");
    assert_eq!(DaemonName::tidied("-- --").as_str(), "localhost");
}

#[test]
fn an_account_name_becomes_a_person() {
    let person = |account: &str| {
        Identity::new(DaemonName::new("home-mac").unwrap(), account)
            .owner()
            .to_string()
    };
    assert_eq!(person("Owen"), "owen@home-mac");
    assert_eq!(person("o.donckers"), "o-donckers@home-mac");
    assert_eq!(person(""), "owner@home-mac");
    assert_eq!(person("botd"), "owner@home-mac");
}

#[test]
fn an_origin_is_json_with_a_typed_via() {
    let typed = identity().local_origin();
    let json = serde_json::to_value(&typed).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "author": "owen@home-mac",
            "via": {"type": "device", "device": "local"},
            "on_behalf_of": []
        })
    );
    let tool = identity().tool_origin(bot("chief"), &[owen()]);
    assert_eq!(
        serde_json::to_value(&tool).unwrap(),
        serde_json::json!({
            "author": "chief@home-mac",
            "via": {"type": "tool"},
            "on_behalf_of": ["owen@home-mac"]
        })
    );
    assert_eq!(serde_json::from_value::<Origin>(json).unwrap(), typed);
}

#[test]
fn a_via_a_newer_daemon_wrote_reads_as_unknown() {
    let origin: Origin = serde_json::from_value(serde_json::json!({
        "author": "a@b", "via": {"type": "webhook", "name": "x"}
    }))
    .unwrap();
    assert_eq!(origin.via(), &Via::Unknown);
}

#[test]
fn a_chain_runs_from_the_person_to_the_author() {
    let typed = identity().local_origin();
    assert_eq!(typed.chain(), vec![owen()]);
    let first = identity().tool_origin(bot("chief"), &typed.chain());
    assert_eq!(first.chain(), vec![owen(), bot("chief")]);
    let second = identity().tool_origin(bot("scout"), &first.chain());
    assert_eq!(second.chain(), vec![owen(), bot("chief"), bot("scout")]);
}

#[test]
fn the_author_is_never_in_the_chain_it_acts_for() {
    let first = identity().tool_origin(bot("chief"), &[owen()]);
    let second = identity().tool_origin(bot("scout"), &first.chain());
    // The chief answers the scout: the loop closes where the chief stood.
    let back = identity().tool_origin(bot("chief"), &second.chain());
    assert_eq!(back.on_behalf_of(), [owen()]);
    assert_eq!(back.chain(), vec![owen(), bot("chief")]);
    // A bot's own call on its own thread, which acts for a chain it is in.
    let own = identity().tool_origin(bot("scout"), &second.chain());
    assert_eq!(own.on_behalf_of(), [owen(), bot("chief")]);
}

#[test]
fn the_daemon_is_never_someone_work_is_done_for() {
    let housekeeping = identity().daemon_origin(&[]);
    assert_eq!(housekeeping.chain(), Vec::new());
    let carried = identity().daemon_origin(&[owen()]);
    assert_eq!(carried.chain(), vec![owen()]);
    // The agent of a session with no bot writes as the daemon, for the person.
    let agent = identity().session_origin(&[owen()]);
    assert_eq!(agent.chain(), vec![owen()]);
    // And whatever chain it is handed, the daemon is not in it.
    let handed = identity().tool_origin(bot("chief"), &[owen(), agent.author().clone()]);
    assert_eq!(handed.on_behalf_of(), [owen()]);
}

#[test]
fn a_long_chain_keeps_its_first_address_and_its_latest() {
    let mut origin = identity().local_origin();
    for n in 0..40 {
        origin = identity().tool_origin(bot(&format!("bot-{n}")), &origin.chain());
    }
    let chain = origin.chain();
    assert_eq!(chain.len(), MAX_CHAIN);
    assert_eq!(chain[0], owen());
    assert_eq!(chain.last(), Some(&bot("bot-39")));
}
