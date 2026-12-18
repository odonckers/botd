//! What the skills of a launch do to the prompts of a pi session.

mod support;

use support::*;

fn botd_skill() -> Skill {
    Skill {
        name: "botd".to_owned(),
        description: "What botd is.".to_owned(),
        body: "You run under botd.\n".to_owned(),
    }
}

fn prompt_texts(rig: &Rig) -> Vec<String> {
    rig.commands("prompt")
        .iter()
        .map(|c| c["message"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_new_session_gets_the_skills_ahead_of_its_first_prompt_only() {
    let script = format!(
        "{}{PROMPT_STARTED}{}{PROMPT_STARTED}{}",
        start("s"),
        run(&["a"]),
        run(&["b"])
    );
    let rig = RigSpec::new(vec![script]).build();
    let mut session = rig.open_skilled(false, None, vec![botd_skill()]).await;
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    session.runtime.start_turn(turn("first")).await.unwrap();
    until(&mut session.events, turn_ended).await;
    let second = TurnInput {
        turn: TurnId::from_u128(2),
        ..turn("second")
    };
    session.runtime.start_turn(second).await.unwrap();
    until(&mut session.events, turn_ended).await;
    assert_eq!(
        prompt_texts(&rig),
        [
            "<skill name=\"botd\">\nYou run under botd.\n</skill>\n\nfirst",
            "second"
        ]
    );
}

#[tokio::test]
async fn a_resumed_session_is_not_given_the_skills_again() {
    let script = format!(
        "{}{PROMPT_STARTED}{}",
        "expect get_state\nreply {\"sessionId\":\"s-new\"}\n\
         expect switch_session\nreply {\"cancelled\":false}\n\
         expect get_state\nreply {\"sessionId\":\"s-old\"}\n\
         expect get_available_models\nreply {\"models\":[]}\n",
        run(&["a"])
    );
    let rig = RigSpec::new(vec![script]).build();
    let sessions = rig.dir.path().join("data/pi-sessions/pi");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(
        sessions.join("2026-12-18T10-00-00-000Z_s-old.jsonl"),
        "{}\n",
    )
    .unwrap();
    let mut session = rig.open_skilled(false, None, vec![botd_skill()]).await;
    session
        .runtime
        .ensure_thread(ensure(Some("s-old")))
        .await
        .unwrap();
    session.runtime.start_turn(turn("again")).await.unwrap();
    until(&mut session.events, turn_ended).await;
    assert_eq!(prompt_texts(&rig), ["again"]);
}

#[tokio::test]
async fn a_resume_that_opened_a_fresh_session_gives_it_the_skills() {
    // The file of the session botd asked for is gone, so pi started another.
    let script = format!("{}{PROMPT_STARTED}{}", start("s-new"), run(&["a"]));
    let rig = RigSpec::new(vec![script]).build();
    let mut session = rig.open_skilled(false, None, vec![botd_skill()]).await;
    session
        .runtime
        .ensure_thread(ensure(Some("s-old")))
        .await
        .unwrap();
    session.runtime.start_turn(turn("again")).await.unwrap();
    until(&mut session.events, turn_ended).await;
    assert_eq!(
        prompt_texts(&rig),
        ["<skill name=\"botd\">\nYou run under botd.\n</skill>\n\nagain"]
    );
}

#[tokio::test]
async fn a_prompt_pi_does_not_accept_leaves_the_skills_for_the_next() {
    let script = format!(
        "{}expect prompt\nreplyerr busy\n{PROMPT_STARTED}{}",
        start("s"),
        run(&["a"])
    );
    let rig = RigSpec::new(vec![script]).build();
    let mut session = rig.open_skilled(false, None, vec![botd_skill()]).await;
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    session.runtime.start_turn(turn("first")).await.unwrap_err();
    session.runtime.start_turn(turn("again")).await.unwrap();
    until(&mut session.events, turn_ended).await;
    let texts = prompt_texts(&rig);
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert!(
        texts[1].starts_with("<skill name=\"botd\">") && texts[1].ends_with("again"),
        "{texts:?}"
    );
}
