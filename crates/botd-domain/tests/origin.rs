//! Addresses and origins: what they accept, how they print and how they chain.

use botd_domain::{Address, DaemonName, DeviceName, MAX_CHAIN, Origin, Via};

fn daemon() -> DaemonName {
    DaemonName::new("home-mac").unwrap()
}

fn bot(name: &str) -> Address {
    Address::bot(name, &daemon()).unwrap()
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
fn a_bot_cannot_have_the_daemons_own_name() {
    assert!(Address::bot("botd", &daemon()).is_err());
    assert_eq!(Address::daemon(&daemon()).to_string(), "botd@home-mac");
}

#[test]
fn a_host_name_becomes_a_daemon_name() {
    for (host, name) in [
        ("Owens-MacBook-Pro.local", "owens-macbook-pro"),
        ("nas", "nas"),
        ("My Mac", "my-mac"),
        ("", "localhost"),
        (".local", "localhost"),
    ] {
        assert_eq!(DaemonName::from_host(host).as_str(), name, "{host:?}");
    }
}

#[test]
fn an_account_name_becomes_a_person() {
    let person = |account: &str| Address::person(account, &daemon()).to_string();
    assert_eq!(person("Owen"), "owen@home-mac");
    assert_eq!(person("o.donckers"), "o-donckers@home-mac");
    assert_eq!(person(""), "owner@home-mac");
    assert_eq!(person("botd"), "owner@home-mac");
}

#[test]
fn an_origin_is_json_with_a_typed_via() {
    let owen = Address::person("owen", &daemon());
    let typed = Origin::on_device(owen.clone(), DeviceName::local());
    let json = serde_json::to_value(&typed).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "author": "owen@home-mac",
            "via": {"type": "device", "device": "local"},
            "on_behalf_of": []
        })
    );
    let tool = Origin::tool(bot("chief"), vec![owen]);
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
    assert_eq!(origin.via, Via::Unknown);
}

#[test]
fn a_chain_runs_from_the_person_to_the_author() {
    let owen = Address::person("owen", &daemon());
    let typed = Origin::on_device(owen.clone(), DeviceName::local());
    assert_eq!(typed.chain(), vec![owen.clone()]);
    let first = Origin::tool(bot("chief"), typed.chain());
    assert_eq!(first.chain(), vec![owen.clone(), bot("chief")]);
    let second = Origin::tool(bot("scout"), first.chain());
    assert_eq!(second.chain(), vec![owen, bot("chief"), bot("scout")]);
}

#[test]
fn an_address_is_in_a_chain_once() {
    let owen = Address::person("owen", &daemon());
    let first = Origin::tool(bot("chief"), vec![owen.clone()]);
    let second = Origin::tool(bot("scout"), first.chain());
    // The chief answers the scout: the loop closes where the chief stood.
    let back = Origin::tool(bot("chief"), second.chain());
    assert_eq!(back.chain(), vec![owen, bot("chief")]);
}

#[test]
fn the_daemon_is_never_someone_work_is_done_for() {
    let owen = Address::person("owen", &daemon());
    let housekeeping = Origin::daemon(&daemon(), Vec::new());
    assert_eq!(housekeeping.chain(), Vec::new());
    let carried = Origin::daemon(&daemon(), vec![owen.clone()]);
    assert_eq!(carried.chain(), vec![owen.clone()]);
    // The agent of a session with no bot writes as the daemon, for the person.
    let agent = Origin::provider(Address::daemon(&daemon()), vec![owen.clone()]);
    assert_eq!(agent.chain(), vec![owen]);
}

#[test]
fn a_long_chain_keeps_its_first_address_and_its_latest() {
    let owen = Address::person("owen", &daemon());
    let mut origin = Origin::on_device(owen.clone(), DeviceName::local());
    for n in 0..40 {
        origin = Origin::tool(bot(&format!("bot-{n}")), origin.chain());
    }
    let chain = origin.chain();
    assert_eq!(chain.len(), MAX_CHAIN);
    assert_eq!(chain[0], owen);
    assert_eq!(chain.last(), Some(&bot("bot-39")));
}
