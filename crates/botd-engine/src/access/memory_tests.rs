//! Scoped memory resolves one current declaration, never just a display name.
use super::{BotDecl, BotsConfig, Directory};
use botd_config::value::ContactMode;
use botd_domain::{BotId, BotName};

const V4: BotId = BotId::from_u128(0xabcd_ef01_2345_4789_abcd_ef01_2345_6789);
const V7: BotId = BotId::from_u128(0x019a_bcde_f012_7345_8abc_def0_1234_5678);

fn bot(name: &str, id: BotId) -> BotDecl {
    let mut bot = BotDecl::for_tests(name);
    bot.id = id;
    bot
}

fn directory(declared: Vec<BotDecl>) -> Directory {
    Directory::new(
        &BotsConfig {
            declared,
            ..BotsConfig::default()
        },
        None,
    )
}

#[test]
fn a_rename_keeps_the_mind_and_a_replacement_gets_its_own() {
    let original = bot("chief", V4);
    let mut renamed = bot("lead", V4);
    renamed.contact = ContactMode::Internal;
    let replacement = bot("chief", V7);
    let first = directory(vec![original.clone()]);
    let current = directory(vec![renamed.clone(), replacement.clone()]);
    let key = BotName::new("bot-abcdef01-2345-4789-abcd-ef0123456789").unwrap();
    assert_eq!(first.memory_agent(V4, &original.name).as_ref(), Some(&key));
    assert_eq!(current.memory_agent(V4, &renamed.name), Some(key));
    assert_eq!(
        current.memory_agent(V7, &replacement.name),
        Some(BotName::new("bot-019abcde-f012-7345-8abc-def012345678").unwrap())
    );
    assert_eq!(current.memory_agent(V4, &original.name), None);
    assert_eq!(current.memory_agent(V7, &renamed.name), None);
    assert_eq!(first.memory_agent(V7, &replacement.name), None);
}

#[test]
fn only_rfc_variant_version_four_or_seven_ids_can_name_a_mind() {
    let derived = BotDecl::for_tests("chief").id;
    assert_eq!(derived.as_uuid().get_version_num(), 5);
    for id in [
        derived,
        BotId::from_u128(0),
        BotId::from_u128(0xabcd_ef01_2345_1789_abcd_ef01_2345_6789),
        BotId::from_u128(0xabcd_ef01_2345_4789_0bcd_ef01_2345_6789),
        BotId::from_u128(0x019a_bcde_f012_7345_cabc_def0_1234_5678),
    ] {
        let chief = bot("chief", id);
        assert_eq!(
            directory(vec![chief.clone()]).memory_agent(id, &chief.name),
            None,
            "{id}"
        );
    }
}

#[test]
fn neither_an_ambiguous_declaration_nor_a_broken_fallback_grants_memory() {
    let chief = bot("chief", V4);
    for other in [bot("other", V4), bot("chief", V7)] {
        let ambiguous = directory(vec![chief.clone(), other.clone()]);
        assert_eq!(ambiguous.memory_agent(chief.id, &chief.name), None);
        assert_eq!(ambiguous.memory_agent(other.id, &other.name), None);
    }
    let previous = directory(vec![chief.clone()]);
    let broken = BotsConfig {
        broken: vec![chief.name.clone()],
        ..BotsConfig::default()
    };
    let fallback = Directory::new(&broken, Some(&previous));
    assert!(fallback.decl(V4).is_some());
    assert_eq!(fallback.memory_agent(V4, &chief.name), None);
    let removed = Directory::new(&BotsConfig::default(), Some(&previous));
    assert_eq!(removed.memory_agent(V4, &chief.name), None);
}
