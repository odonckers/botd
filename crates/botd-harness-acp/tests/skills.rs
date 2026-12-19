//! What the skills of a launch do to the prompts of an ACP session.

mod support;

use support::*;

fn botd_skill() -> Skill {
    Skill {
        name: "botd".to_owned(),
        description: "What botd is.".to_owned(),
        body: "You run under botd.\n".to_owned(),
    }
}

#[tokio::test]
async fn a_new_session_gets_the_skills_in_its_first_prompt_only() {
    let session = format!(
        "{}expect session/new\nreply {}\nexpect session/prompt\n{}expect session/prompt\n{}",
        init(LOAD),
        vibe_session("sess-1", "ask"),
        END_TURN,
        END_TURN,
    );
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session {
        runtime,
        mut events,
    } = rig
        .open_skilled(false, None, vec![botd_skill()])
        .await
        .unwrap();
    runtime.ensure_thread(ensure(ASK, None)).await.unwrap();
    runtime.start_turn(turn(ASK, "first")).await.unwrap();
    until(&mut events, turn_ended).await;
    let second = TurnInput {
        turn: TurnId::from_u128(2),
        ..turn(ASK, "second")
    };
    runtime.start_turn(second).await.unwrap();
    until(&mut events, turn_ended).await;

    let prompts: Vec<Value> = rig
        .received()
        .into_iter()
        .filter(|m| m["method"] == "session/prompt")
        .collect();
    assert_eq!(prompts.len(), 2);
    let first = &prompts[0]["params"]["prompt"];
    assert_eq!(
        first[0]["text"],
        "<skill name=\"botd\">\nYou run under botd.\n</skill>"
    );
    assert_eq!(first[1]["text"], "first");
    assert_eq!(prompts[1]["params"]["prompt"][0]["text"], "second");
    runtime.close().await;
}

#[tokio::test]
async fn a_resumed_session_is_not_given_the_skills_again() {
    let session = format!(
        "{}expect session/load\nreply {{\"modes\":{{\"currentModeId\":\"ask\",\"availableModes\":[{{\"id\":\"ask\",\"name\":\"Ask\"}}]}}}}\nexpect session/prompt\n{}",
        init(LOAD),
        END_TURN
    );
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session {
        runtime,
        mut events,
    } = rig
        .open_skilled(false, None, vec![botd_skill()])
        .await
        .unwrap();
    runtime
        .ensure_thread(ensure(ASK, Some("sess-old")))
        .await
        .unwrap();
    runtime.start_turn(turn(ASK, "again")).await.unwrap();
    until(&mut events, turn_ended).await;
    let prompt = rig
        .received()
        .into_iter()
        .find(|m| m["method"] == "session/prompt")
        .unwrap();
    assert_eq!(prompt["params"]["prompt"].as_array().unwrap().len(), 1);
    assert_eq!(prompt["params"]["prompt"][0]["text"], "again");
    runtime.close().await;
}
