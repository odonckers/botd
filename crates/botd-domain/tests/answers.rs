//! Which answers fit a request, through `RequestDetails::accepts`.

use std::collections::BTreeMap;

use botd_domain::{
    ApprovalAction, Question, QuestionAnswer, RequestAnswer, RequestDetails, RequestOption,
};

fn option(id: &str) -> RequestOption {
    RequestOption {
        id: id.to_owned(),
        label: id.to_owned(),
        description: None,
    }
}

fn question(id: &str, multi_select: bool, free_text: bool) -> Question {
    Question {
        id: id.to_owned(),
        prompt: "?".to_owned(),
        options: vec![option("a"), option("b")],
        multi_select,
        free_text,
    }
}

fn pick(ids: &[&str]) -> QuestionAnswer {
    QuestionAnswer {
        selected: ids.iter().map(|&s| s.to_owned()).collect(),
        text: None,
    }
}

fn answers(pairs: &[(&str, QuestionAnswer)]) -> RequestAnswer {
    RequestAnswer::Answers {
        answers: pairs
            .iter()
            .map(|(id, a)| ((*id).to_owned(), a.clone()))
            .collect::<BTreeMap<_, _>>(),
    }
}

fn two_questions() -> RequestDetails {
    RequestDetails::Question {
        questions: vec![question("q1", false, false), question("q2", true, true)],
    }
}

#[test]
fn every_question_answered_with_known_options_fits() {
    let details = two_questions();
    assert!(details.accepts(&answers(&[("q1", pick(&["a"])), ("q2", pick(&["a", "b"]))])));
    let typed = QuestionAnswer {
        selected: vec![],
        text: Some("my own".to_owned()),
    };
    assert!(details.accepts(&answers(&[("q1", pick(&["b"])), ("q2", typed)])));
}

#[test]
fn an_answer_that_neither_picks_nor_types_does_not_fit() {
    let details = two_questions();
    let empty = QuestionAnswer {
        selected: vec![],
        text: None,
    };
    assert!(!details.accepts(&answers(&[("q1", pick(&["a"])), ("q2", empty)])));
}

#[test]
fn an_answer_to_a_question_that_was_not_asked_does_not_fit() {
    let details = two_questions();
    assert!(!details.accepts(&answers(&[
        ("q1", pick(&["a"])),
        ("q2", pick(&["a"])),
        ("q3", pick(&["a"])),
    ])));
}

#[test]
fn a_missing_answer_does_not_fit() {
    assert!(!two_questions().accepts(&answers(&[("q1", pick(&["a"]))])));
}

#[test]
fn single_select_free_text_and_options_are_enforced() {
    let details = two_questions();
    let typed = QuestionAnswer {
        selected: vec![],
        text: Some("x".to_owned()),
    };
    assert!(!details.accepts(&answers(&[("q1", pick(&["a", "b"])), ("q2", pick(&["a"]))])));
    assert!(!details.accepts(&answers(&[("q1", typed), ("q2", pick(&["a"]))])));
    assert!(!details.accepts(&answers(&[("q1", pick(&["z"])), ("q2", pick(&["a"]))])));
}

#[test]
fn an_approval_takes_one_of_its_own_options() {
    let details = RequestDetails::Approval {
        action: ApprovalAction::FileChange,
        summary: "edit".to_owned(),
        options: vec![option("allow")],
    };
    let choose = |o: &str| RequestAnswer::Choose {
        option: o.to_owned(),
    };
    assert!(details.accepts(&choose("allow")));
    assert!(!details.accepts(&choose("deny")));
    assert!(!details.accepts(&answers(&[])));
    assert!(!two_questions().accepts(&choose("a")));
}
