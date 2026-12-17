//! The fake provider's script: one step per line, turns separated by `---`.
//!
//! ```text
//! # turn 1: answers after an approval
//! started
//! say Looking at the parser.
//! ask Run cargo test?
//! command cargo test
//! done test result: ok
//! complete
//! ---
//! # turn 2: never ends until interrupted
//! started
//! hang
//! ```
//!
//! The n-th turn a fake process is given runs the n-th turn of the script.
//! A turn whose steps run out completes.

use std::fmt;

/// One step of a scripted turn.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Step {
    /// `started`: confirms the turn started. Until then the turn is starting.
    Started,
    /// `say <text>`: a completed assistant message.
    Say(String),
    /// `stream <text>`: the text as deltas, word by word, then the message.
    Stream(String),
    /// `think <text>`: a completed reasoning item.
    Think(String),
    /// `command <command>`: a command item, left in progress.
    Command(String),
    /// `done <output>`: closes the last open command, exit code 0.
    Done(String),
    /// `ask <summary>`: an approval with options `allow` and `deny`. Waits
    /// for the answer before the next step.
    Ask(String),
    /// `usage <input tokens> <output tokens>`.
    Usage(u64, u64),
    /// `complete`: ends the turn completed.
    Complete,
    /// `fail <message>`: ends the turn failed.
    Fail(String),
    /// `drop`: ends the turn interrupted, the prompt dropped unread.
    Drop,
    /// `broken`: ends the turn completed and says its native thread can
    /// take no other turn. The process runs on.
    Broken,
    /// `hang`: waits until interrupted.
    Hang,
    /// `ignore-interrupts`: from here on, interrupts are acknowledged and ignored.
    IgnoreInterrupts,
    /// `ignore-eof`: from here on, the process keeps running when its stdin closes.
    IgnoreEof,
    /// `reject-answers`: from here on, answers are refused with an error and
    /// the request stays open.
    RejectAnswers,
    /// `swallow-answers`: from here on, answers are logged and never
    /// acknowledged, as by a provider that stopped reading.
    SwallowAnswers,
    /// `grandchild`: starts a long `sleep` in the process group and leaves it running.
    Grandchild,
    /// `sleep <milliseconds>`.
    Sleep(u64),
    /// `die <exit code>`: exits at once, mid-turn.
    Die(i32),
    /// `stray <text>`: a completed message the session reports for another
    /// thread, as an adapter that mixed up its threads would.
    Stray(String),
    /// `vanish`: exits at once, and the session reports nothing of the
    /// turn, as an adapter that lost track of it would.
    Vanish,
}

/// The turns of a script, in order.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Script {
    pub turns: Vec<Vec<Step>>,
}

/// A line the script parser did not understand.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ScriptError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "script line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ScriptError {}

impl Script {
    pub fn parse(text: &str) -> Result<Self, ScriptError> {
        let mut turns = Vec::new();
        let mut turn = Vec::new();
        for (n, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line == "---" {
                turns.push(std::mem::take(&mut turn));
                continue;
            }
            let step = parse_step(line).map_err(|message| ScriptError {
                line: n + 1,
                message,
            })?;
            turn.push(step);
        }
        turns.push(turn);
        Ok(Self { turns })
    }
}

fn parse_step(line: &str) -> Result<Step, String> {
    let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
    let rest = rest.trim();
    let text = || {
        if rest.is_empty() {
            Err(format!("`{word}` needs text"))
        } else {
            Ok(rest.to_owned())
        }
    };
    let number = |s: &str| {
        s.parse()
            .map_err(|_| format!("`{word}`: `{s}` is not a number"))
    };
    Ok(match word {
        "started" => Step::Started,
        "say" => Step::Say(text()?),
        "stream" => Step::Stream(text()?),
        "think" => Step::Think(text()?),
        "command" => Step::Command(text()?),
        "done" => Step::Done(rest.to_owned()),
        "ask" => Step::Ask(text()?),
        "usage" => {
            let (input, output) = rest
                .split_once(' ')
                .ok_or("`usage` needs input and output token counts")?;
            Step::Usage(number(input)?, number(output.trim())?)
        }
        "complete" => Step::Complete,
        "fail" => Step::Fail(text()?),
        "drop" => Step::Drop,
        "broken" => Step::Broken,
        "hang" => Step::Hang,
        "ignore-interrupts" => Step::IgnoreInterrupts,
        "ignore-eof" => Step::IgnoreEof,
        "reject-answers" => Step::RejectAnswers,
        "swallow-answers" => Step::SwallowAnswers,
        "grandchild" => Step::Grandchild,
        "sleep" => Step::Sleep(number(rest)?),
        "stray" => Step::Stray(text()?),
        "vanish" => Step::Vanish,
        "die" => Step::Die(
            rest.parse()
                .map_err(|_| format!("`die`: `{rest}` is not an exit code"))?,
        ),
        other => return Err(format!("unknown step `{other}`")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_split_on_dashes_and_comments_are_skipped() {
        let script =
            Script::parse("# first\nstarted\nsay hi there\n---\nusage 10 5\nhang\n").unwrap();
        assert_eq!(
            script.turns,
            vec![
                vec![Step::Started, Step::Say("hi there".to_owned())],
                vec![Step::Usage(10, 5), Step::Hang],
            ]
        );
    }

    #[test]
    fn an_unknown_step_names_its_line() {
        assert_eq!(
            Script::parse("started\nexplode\n"),
            Err(ScriptError {
                line: 2,
                message: "unknown step `explode`".to_owned()
            })
        );
    }
}
