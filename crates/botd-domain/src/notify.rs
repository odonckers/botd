//! What a server may tell the person about, and which of it a notifier
//! takes.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// What a server may notify about.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum NotifiedEvent {
    /// Something waits on the person.
    Decision,
    TaskFinished,
    TaskFailed,
    TurnFinished,
    TurnFailed,
}

impl NotifiedEvent {
    /// The names of the events, as the wire and the configuration write them.
    pub const NAMES: &'static [&'static str] = &[
        "decision",
        "task_finished",
        "task_failed",
        "turn_finished",
        "turn_failed",
    ];

    /// The event written as `name`.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "decision" => Self::Decision,
            "task_finished" => Self::TaskFinished,
            "task_failed" => Self::TaskFailed,
            "turn_finished" => Self::TurnFinished,
            "turn_failed" => Self::TurnFailed,
            _ => return None,
        })
    }
}

/// Which events a notifier or a notifying front end takes.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum EventFilter {
    /// Every event the server notifies about.
    #[default]
    All,
    Only(BTreeSet<NotifiedEvent>),
}

impl EventFilter {
    pub fn takes(&self, event: NotifiedEvent) -> bool {
        match self {
            Self::All => true,
            Self::Only(events) => events.contains(&event),
        }
    }
}

impl From<Option<Vec<NotifiedEvent>>> for EventFilter {
    /// The wire's form: no list takes every event.
    fn from(events: Option<Vec<NotifiedEvent>>) -> Self {
        events.map_or(Self::All, |e| Self::Only(e.into_iter().collect()))
    }
}

impl From<&EventFilter> for Option<Vec<NotifiedEvent>> {
    fn from(filter: &EventFilter) -> Self {
        match filter {
            EventFilter::All => None,
            EventFilter::Only(events) => Some(events.iter().copied().collect()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_the_serialized_form() {
        for name in NotifiedEvent::NAMES {
            let event = NotifiedEvent::from_name(name).expect(name);
            assert_eq!(
                serde_json::to_string(&event).unwrap(),
                format!("\"{name}\"")
            );
        }
        assert_eq!(NotifiedEvent::from_name("nope"), None);
    }

    #[test]
    fn a_filter_takes_all_or_only_the_named_events() {
        let only = EventFilter::from(Some(vec![NotifiedEvent::Decision]));
        assert!(only.takes(NotifiedEvent::Decision));
        assert!(!only.takes(NotifiedEvent::TaskFailed));
        let all = EventFilter::from(None);
        assert!(all.takes(NotifiedEvent::TurnFailed));
        assert_eq!(Option::<Vec<_>>::from(&all), None);
        assert_eq!(Option::from(&only), Some(vec![NotifiedEvent::Decision]));
    }
}
