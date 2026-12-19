//! What an agent may write, and how long.
//!
//! A task's title and status line go to every front end in the shell, so
//! what an agent writes in them is bounded. The rest is kept in the log and
//! sent when asked for, but is bounded too, so that one runaway agent cannot
//! fill the store or a frame. A limit counts characters, and `decide` refuses
//! a text over it with [`Rejection::TooLong`], so nothing over a limit is
//! recorded.

use serde::{Deserialize, Serialize};

use crate::rejection::Rejection;

/// The longest title of a task or a thread, in characters.
pub const TITLE_LIMIT: usize = 120;

/// The longest status line, in characters.
pub const LINE_LIMIT: usize = 500;

/// The longest question of a decision, in characters. It goes to every
/// front end in the shell, so it is bounded like a status line.
pub const QUESTION_LIMIT: usize = 1_000;

/// The longest option of a decision, in characters.
pub const OPTION_LIMIT: usize = 120;

/// The longest brief, prompt, summary, reason or message, in characters.
pub const TEXT_LIMIT: usize = 20_000;

/// The longest key of a setting, in characters.
pub const SETTING_KEY_LIMIT: usize = 200;

/// The longest value a setting is changed to, in characters.
pub const SETTING_LIMIT: usize = 8_000;

/// The longest soul, in characters, as [Souls](../../docs/souls.md) says.
pub const SOUL_LIMIT: usize = 16_000;

/// The longest item in a thread's inbox, in characters: a text of
/// [`TEXT_LIMIT`] with the lines that frame it.
pub const INBOX_LIMIT: usize = TEXT_LIMIT + 2_000;

/// The longest approval, in characters: an item of [`INBOX_LIMIT`] with the
/// lines that say which step it is for, so a step that passes ungated is
/// never refused for the lines an approval adds.
pub const APPROVAL_LIMIT: usize = INBOX_LIMIT + 2_000;

/// At most `limit` characters of `text`, ending in an ellipsis where it was
/// cut.
pub fn clip(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut clipped: String = text.chars().take(limit.saturating_sub(1)).collect();
    clipped.push('…');
    clipped
}

/// Which text a limit is on.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TextField {
    Title,
    StatusLine,
    /// What a task is.
    Brief,
    /// What a worker is asked to do.
    Prompt,
    /// How a task ended well.
    Summary,
    /// Why a task ended badly.
    Reason,
    /// What waits in a thread's inbox.
    Message,
    /// What a decision asks.
    Question,
    /// What an approval waits for: the whole step, so the person sees all of it.
    Approval,
    /// One choice a decision offers.
    Option,
    /// What the person answers a decision.
    Answer,
    /// A thought handed to a bot.
    Capture,
    /// A line a bot adds to a task's journal from a thought handed to it.
    Note,
    /// The key a setting change names.
    SettingKey,
    /// A folder an agent names, as an absolute path.
    Path,
    /// The value a setting is changed to.
    Setting,
    /// A bot's soul.
    Soul,
}

impl TextField {
    pub const fn limit(self) -> usize {
        match self {
            Self::Title => TITLE_LIMIT,
            Self::StatusLine => LINE_LIMIT,
            Self::Question => QUESTION_LIMIT,
            Self::Option => OPTION_LIMIT,
            Self::SettingKey | Self::Path => SETTING_KEY_LIMIT,
            Self::Setting => SETTING_LIMIT,
            Self::Soul => SOUL_LIMIT,
            Self::Brief
            | Self::Prompt
            | Self::Summary
            | Self::Reason
            | Self::Answer
            | Self::Capture
            | Self::Note => TEXT_LIMIT,
            Self::Message => INBOX_LIMIT,
            Self::Approval => APPROVAL_LIMIT,
        }
    }

    /// What the text is called in a sentence.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::StatusLine => "status line",
            Self::Brief => "brief",
            Self::Prompt => "prompt",
            Self::Summary => "summary",
            Self::Reason => "reason",
            Self::Message => "message",
            Self::Question => "question",
            Self::Approval => "approval",
            Self::Option => "option",
            Self::Answer => "answer",
            Self::Capture => "thought",
            Self::Note => "note",
            Self::SettingKey => "setting key",
            Self::Path => "path",
            Self::Setting => "setting value",
            Self::Soul => "soul",
        }
    }

    /// `text` when it says something and fits this field, or why it does not.
    /// A text of nothing but blanks is refused as empty, however long it is,
    /// so a field that needs words fails the same way each time.
    pub fn require(self, text: &str) -> Result<(), Rejection> {
        if text.trim().is_empty() {
            Err(Rejection::EmptyMessage)
        } else {
            self.check(text)
        }
    }

    /// `text` when it says something, fits this field and is one line with no
    /// control character, as a folder or a title that is shown on one line
    /// must be.
    pub fn require_line(self, text: &str) -> Result<(), Rejection> {
        self.require(text)?;
        self.no_control(text)
    }

    /// `text` when it holds no control character, or why it does.
    pub fn no_control(self, text: &str) -> Result<(), Rejection> {
        if text.chars().any(char::is_control) {
            Err(Rejection::ControlCharacter { field: self })
        } else {
            Ok(())
        }
    }

    /// `text` when it holds no control character but line breaks and tabs,
    /// as a prompt written as prose may.
    pub fn no_control_in_prose(self, text: &str) -> Result<(), Rejection> {
        if text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            Err(Rejection::ControlCharacter { field: self })
        } else {
            Ok(())
        }
    }

    /// `text` as it is when it fits this field, or why it does not. Use it
    /// where an empty text is allowed, as for a title that has a default.
    pub fn check(self, text: &str) -> Result<(), Rejection> {
        // A text that is longer in bytes than a character can be wide is over
        // without counting its characters.
        if text.len() <= self.limit() || text.chars().count() <= self.limit() {
            Ok(())
        } else {
            Err(Rejection::TooLong {
                field: self,
                limit: self.limit(),
            })
        }
    }
}

/// A title for a thread or a task: the first line of `text`, cut short to
/// [`TITLE_LIMIT`] characters, the last of them `…` when it was cut.
pub fn title_of(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty());
    let line = line.unwrap_or("");
    match line.char_indices().nth(TITLE_LIMIT) {
        Some(_) => {
            let kept = line
                .char_indices()
                .nth(TITLE_LIMIT - 1)
                .map_or(line.len(), |(end, _)| end);
            format!("{}…", line[..kept].trim_end())
        }
        None => line.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipping_counts_characters_not_bytes() {
        let text = "é".repeat(10);
        assert_eq!(clip(&text, 10), text);
        assert_eq!(clip(&text, 4).chars().count(), 4);
        assert!(clip(&text, 4).ends_with('…'));
    }

    #[test]
    fn a_title_is_the_first_line_cut_short() {
        assert_eq!(
            title_of("Fix the build\n\nIt fails on main."),
            "Fix the build"
        );
        assert_eq!(title_of("\n  \n  Second  \n"), "Second");
        assert_eq!(title_of(""), "");
        let exact = "x".repeat(TITLE_LIMIT);
        assert_eq!(title_of(&exact), exact);
        let long = "x".repeat(300);
        let title = title_of(&long);
        assert_eq!(title.chars().count(), TITLE_LIMIT);
        assert!(title.ends_with('…'));
        assert!(TextField::Title.check(&title).is_ok());
    }

    #[test]
    fn a_limit_counts_characters_and_a_text_over_it_is_refused_with_its_field() {
        let at = "é".repeat(LINE_LIMIT);
        assert!(
            TextField::StatusLine.check(&at).is_ok(),
            "bytes are not counted"
        );
        let over = "é".repeat(LINE_LIMIT + 1);
        assert_eq!(
            TextField::StatusLine.check(&over),
            Err(Rejection::TooLong {
                field: TextField::StatusLine,
                limit: LINE_LIMIT
            })
        );
    }
}
