//! What an agent may do with a key.

/// What an agent may do with a key of a file it may `configure`. Each key
/// of the schema names one, so the question is decided where the key is
/// declared and not by matching names afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentPolicy {
    /// An agent may change it at once, as far as its `configure` list
    /// reaches the file.
    Free,
    /// An agent may ask, and the change waits for the person's yes in the
    /// decision queue. The sentence says why, as the person reads it.
    Held(&'static str),
    /// No agent changes it, whoever says yes. The sentence says why.
    Never(&'static str),
}

impl AgentPolicy {
    /// The sentence for the docs, or `None` for a key an agent changes at
    /// once.
    pub fn note(self) -> Option<String> {
        match self {
            Self::Free => None,
            Self::Held(why) => Some(format!(
                "An agent's change to it waits for your yes, because {why}."
            )),
            Self::Never(why) => Some(format!("No agent changes it, because {why}.")),
        }
    }
}
