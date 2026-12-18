//! The skills an adapter without a system prompt puts ahead of a prompt.

use botd_harness::{Skill, skills_text};

fn skill(name: &str, body: &str) -> Skill {
    Skill {
        name: name.to_owned(),
        description: "x".to_owned(),
        body: body.to_owned(),
    }
}

#[test]
fn no_skills_make_no_text() {
    assert_eq!(skills_text(&[]), None);
}

#[test]
fn each_skill_is_a_named_block_and_blocks_are_a_paragraph_apart() {
    let text = skills_text(&[skill("botd", "One.\n"), skill("other", "Two.")]).unwrap();
    assert_eq!(
        text,
        "<skill name=\"botd\">\nOne.\n</skill>\n\n<skill name=\"other\">\nTwo.\n</skill>"
    );
}
