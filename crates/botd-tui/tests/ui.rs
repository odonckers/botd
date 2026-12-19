//! The TUI driven by keys and taps and drawn to a test terminal, against
//! hand-built mirrors of a server's state.

use std::collections::BTreeMap;

use botd_client::domain::{
    ApprovalAction, Attention, ClosedStatus, DecisionAnswer, DecisionId, DecisionKind,
    HarnessContent, ItemId, ItemOutcome, LogId, ModelId, ModelSelection, PermissionMode, ProfileId,
    ProjectId, RequestAnswer, RequestDetails, RequestId, RequestOption, ThreadEvent, ThreadId,
    ThreadStream, Timestamp, TurnCheckpoint, TurnId, TurnOutcome, UserMessage,
};
use botd_client::protocol::{
    AgentDecision, Decision, ProjectSummary, Role, ShellSnapshot, ThreadStatus, ThreadSummary,
};
use botd_client::{ShellMirror, Status, Streaming, SyncState, ThreadMirror, View};
use botd_tui::{Command, Data, Effect, Event, Host, Model, Screen};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::style::Color;

const HOME: &str = "/work/demo";
const THREAD: ThreadId = ThreadId::from_u128(10);
const PROJECT: ProjectId = ProjectId::from_u128(20);
const TURN: TurnId = TurnId::from_u128(30);
const REQUEST: RequestId = RequestId::from_u128(40);
const SECOND: RequestId = RequestId::from_u128(41);
const OTHER: ThreadId = ThreadId::from_u128(11);

fn model_selection() -> ModelSelection {
    ModelSelection {
        model: ModelId("sonnet".to_owned()),
        options: BTreeMap::new(),
    }
}

fn profile() -> ProfileId {
    ProfileId("claude".to_owned())
}

/// The TUI with the server state it reads, as the runtime holds them.
struct Ui {
    model: Model,
    shell: View<ShellMirror>,
    thread: Option<View<ThreadMirror>>,
    status: Status,
    effects: Vec<Effect>,
}

impl Ui {
    fn new(width: u16, height: u16) -> Self {
        Self {
            model: Model::new(HOME.to_owned(), (width, height)),
            shell: View {
                sync: SyncState::Live,
                mirror: Some(ShellMirror {
                    sequence: None,
                    shell: ShellSnapshot::default(),
                }),
            },
            thread: None,
            status: Status::Connected {
                server: "botd".to_owned(),
                log_id: LogId::from_u128(1),
                role: Role::Operator,
            },
            effects: Vec::new(),
        }
    }

    fn send(&mut self, event: Event) {
        let data = Data {
            shell: &self.shell,
            thread: self.thread.as_ref(),
            status: &self.status,
        };
        let effects = botd_tui::update(&mut self.model, event, &data);
        self.effects.extend(effects);
    }

    /// Types keys: plain characters, or `<enter>`, `<esc>`, `<tab>`,
    /// `<c-x>` for control-x.
    fn keys(&mut self, keys: &str) {
        let mut rest = keys;
        while !rest.is_empty() {
            let (key, next) = if let Some(after) = rest.strip_prefix('<') {
                let end = after.find('>').expect("closed key name");
                let name = &after[..end];
                let key = match name {
                    "enter" => KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                    "esc" => KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
                    "tab" => KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
                    "bs" => KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
                    "down" => KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
                    "s-enter" => KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
                    "a-enter" => KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT),
                    _ => {
                        let c = name.strip_prefix("c-").expect("known key name");
                        KeyEvent::new(
                            KeyCode::Char(c.chars().next().unwrap()),
                            KeyModifiers::CONTROL,
                        )
                    }
                };
                (key, &after[end + 1..])
            } else {
                let c = rest.chars().next().unwrap();
                let mods = if c.is_uppercase() {
                    KeyModifiers::SHIFT
                } else {
                    KeyModifiers::NONE
                };
                (KeyEvent::new(KeyCode::Char(c), mods), &rest[c.len_utf8()..])
            };
            self.send(Event::Key(key));
            rest = next;
        }
    }

    fn tap(&mut self, x: u16, y: u16) {
        self.send(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        }));
    }

    /// Taps the place [`find`](Self::find) finds `text`.
    fn tap_text(&mut self, text: &str) {
        let (x, y) = self
            .find(text)
            .unwrap_or_else(|| panic!("{text:?} is not on screen:\n{}", self.screen()));
        self.tap(x, y);
    }

    fn terminal(&self) -> Terminal<TestBackend> {
        let (width, height) = self.model.size;
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let data = Data {
            shell: &self.shell,
            thread: self.thread.as_ref(),
            status: &self.status,
        };
        terminal
            .draw(|frame| botd_tui::render(frame, &self.model, &data))
            .unwrap();
        terminal
    }

    fn rows(&self) -> Vec<String> {
        let terminal = self.terminal();
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    fn screen(&self) -> String {
        self.rows().join("\n")
    }

    /// What the TUI would tell its terminal now.
    fn wanted(&self) -> botd_tui::Wanted {
        let data = Data {
            shell: &self.shell,
            thread: self.thread.as_ref(),
            status: &self.status,
        };
        botd_tui::wanted(&self.model, &data)
    }

    /// Where `text` is first drawn, from the bottom: the options bar wins
    /// over the same words in the conversation.
    fn find(&self, text: &str) -> Option<(u16, u16)> {
        self.rows().iter().enumerate().rev().find_map(|(y, row)| {
            let at = row.find(text)?;
            let x = row[..at].chars().count();
            Some((u16::try_from(x).ok()?, u16::try_from(y).ok()?))
        })
    }

    fn shows(&self, text: &str) -> bool {
        self.find(text).is_some()
    }

    fn with_session(&mut self, events: &[ThreadEvent]) {
        let shell = &mut self.shell.mirror.as_mut().unwrap().shell;
        shell.projects = vec![ProjectSummary {
            id: PROJECT,
            title: "demo".to_owned(),
            root: HOME.to_owned(),
            created_at: Timestamp(0),
        }];
        shell.threads = vec![ThreadSummary {
            id: THREAD,
            project: PROJECT,
            title: "say hi".to_owned(),
            profile: profile(),
            model: model_selection(),
            permission_mode: PermissionMode::ApprovalRequired,
            tools: botd_client::domain::Tools::all(),
            origin: botd_client::domain::ThreadOrigin::Session,
            bot: None,
            task: None,
            parent: None,
            status: ThreadStatus::Running,
            archived: false,
            turns: 1,
            queued_turns: 0,
            open_decisions: 0,
            created_at: Timestamp(0),
            last_activity_at: Timestamp(0),
        }];
        self.set_thread(events, Vec::new());
    }

    fn set_thread(&mut self, events: &[ThreadEvent], streaming: Vec<Streaming>) {
        self.replace_thread(events, streaming);
        self.send(Event::Changed);
    }

    /// Replaces the thread's mirror without telling the update function,
    /// as when a key is read before the change that came first.
    fn replace_thread(&mut self, events: &[ThreadEvent], streaming: Vec<Streaming>) {
        let mut stream = ThreadStream::new(THREAD);
        for event in events {
            stream.apply(event, Timestamp(0)).unwrap();
        }
        self.thread = Some(View {
            sync: SyncState::Live,
            mirror: Some(ThreadMirror {
                sequence: None,
                stream,
                elided: std::collections::BTreeSet::new(),
                streaming,
            }),
        });
    }
}

fn created() -> ThreadEvent {
    ThreadEvent::ThreadCreated {
        spec: botd_client::domain::ThreadSpec {
            project: PROJECT,
            title: "say hi".to_owned(),
            profile: profile(),
            model: model_selection(),
            permission_mode: PermissionMode::ApprovalRequired,
            tools: botd_client::domain::Tools::all(),
            origin: botd_client::domain::ThreadOrigin::Session,
            ..botd_client::domain::ThreadSpec::for_test()
        },
        role: botd_client::domain::ThreadRole::Session,
    }
}

fn running(prompt: &str) -> Vec<ThreadEvent> {
    vec![
        created(),
        ThreadEvent::TurnQueued {
            turn: TURN,
            item: ItemId::from_u128(1),
            message: UserMessage {
                text: prompt.to_owned(),
                attachments: Vec::new(),
            },
            carries: None,
            hops: botd_client::domain::Hops::ZERO,
        },
        ThreadEvent::TurnStarting {
            turn: TURN,
            profile: profile(),
            model: model_selection(),
            permission_mode: PermissionMode::ApprovalRequired,
        },
        ThreadEvent::TurnRunning { turn: TURN },
    ]
}

fn reply(text: &str) -> Vec<ThreadEvent> {
    vec![
        ThreadEvent::ItemRecorded {
            turn: TURN,
            item: ItemId::from_u128(2),
            content: HarnessContent::AssistantMessage {
                text: text.to_owned(),
            },
            outcome: Some(ItemOutcome {
                status: ClosedStatus::Completed,
                result: None,
            }),
        },
        ThreadEvent::TurnFinishing {
            turn: TURN,
            outcome: TurnOutcome::Completed,
        },
        ThreadEvent::TurnSettled {
            turn: TURN,
            checkpoint: TurnCheckpoint::NotCaptured,
        },
    ]
}

fn approval() -> ThreadEvent {
    let option = |id: &str, label: &str| RequestOption {
        id: id.to_owned(),
        label: label.to_owned(),
        description: None,
    };
    ThreadEvent::RequestOpened {
        turn: TURN,
        request: REQUEST,
        details: RequestDetails::Approval {
            action: ApprovalAction::Command,
            summary: "ls -la".to_owned(),
            options: vec![option("allow", "Allow"), option("deny", "Deny")],
        },
    }
}

/// Starts a session from the picker with `prompt` and returns the effect.
fn start_session(ui: &mut Ui, prompt: &str) {
    ui.keys("<enter>");
    ui.keys(prompt);
    ui.keys("<enter>");
}

#[test]
fn a_session_starts_from_the_picker_and_streams_its_reply() {
    let mut ui = Ui::new(120, 30);
    assert!(ui.shows("Sessions"), "{}", ui.screen());
    assert!(ui.shows("+ New session in demo"), "{}", ui.screen());

    start_session(&mut ui, "say hi");
    assert_eq!(
        ui.effects,
        [Effect::Start {
            root: HOME.to_owned(),
            title: "say hi".to_owned(),
            prompt: "say hi".to_owned(),
        }]
    );
    assert!(ui.shows("starting the session…"), "{}", ui.screen());

    ui.send(Event::Started {
        root: HOME.to_owned(),
        thread: THREAD,
    });
    assert_eq!(ui.model.screen, Screen::Thread(THREAD));
    ui.with_session(&running("say hi"));
    ui.set_thread(
        &running("say hi"),
        vec![Streaming {
            turn: TURN,
            item: ItemId::from_u128(2),
            channel: botd_client::domain::DeltaChannel::AssistantText,
            text: "hel".to_owned(),
        }],
    );
    assert!(ui.shows("› say hi"), "{}", ui.screen());
    assert!(ui.shows("hel"), "{}", ui.screen());
    assert!(ui.shows("working…"), "{}", ui.screen());
    assert!(
        ui.shows("Decisions"),
        "the task pane is on the right when wide"
    );

    let mut events = running("say hi");
    events.extend(reply("hello there"));
    ui.set_thread(&events, Vec::new());
    assert!(ui.shows("hello there"), "{}", ui.screen());
    assert!(!ui.shows("working…"), "{}", ui.screen());
}

#[test]
fn a_message_sent_in_a_session_goes_to_its_thread() {
    let mut ui = Ui::new(100, 24);
    let mut events = running("say hi");
    events.extend(reply("hello there"));
    ui.with_session(&events);
    ui.keys("<down><enter>");
    assert_eq!(ui.model.screen, Screen::Thread(THREAD), "{}", ui.screen());
    ui.keys("ithanks<enter>");
    assert_eq!(
        ui.effects,
        [Effect::Send {
            thread: THREAD,
            command: Command::Message("thanks".to_owned()),
        }]
    );
}

#[test]
fn a_permission_prompt_is_answered_in_place_by_key_or_tap() {
    let mut ui = Ui::new(120, 30);
    ui.with_session(&running("list files"));
    ui.keys("<down><enter>i");
    assert_eq!(
        ui.model.focus,
        botd_tui::Focus::Composer(botd_tui::Mode::Insert)
    );

    let mut events = running("list files");
    events.push(approval());
    ui.set_thread(&events, Vec::new());
    assert!(ui.shows("Allow this command?"), "{}", ui.screen());
    assert!(ui.shows("ls -la"), "{}", ui.screen());
    assert_eq!(
        ui.model.focus,
        botd_tui::Focus::Transcript,
        "an open request takes focus from an empty composer"
    );

    ui.keys("1");
    let answer = |option: &str| Effect::Send {
        thread: THREAD,
        command: Command::Answer {
            request: REQUEST,
            answer: RequestAnswer::Choose {
                option: option.to_owned(),
            },
        },
    };
    assert_eq!(ui.effects, [answer("allow")]);

    ui.tap_text("2 Deny");
    assert_eq!(ui.effects, [answer("allow"), answer("deny")]);
}

#[test]
fn at_forty_columns_every_pane_opens_from_the_options_bar() {
    let mut ui = Ui::new(40, 20);
    let mut events = running("say hi");
    events.extend(reply("hello there, this reply wraps at phone width"));
    ui.with_session(&events);
    ui.keys("<esc>");
    ui.tap_text("sessions");
    assert!(ui.shows("Sessions"), "{}", ui.screen());
    ui.tap_text("say hi");
    assert_eq!(ui.model.screen, Screen::Thread(THREAD));
    assert!(
        !ui.shows("Decisions"),
        "no task pane beside the conversation"
    );
    assert!(ui.shows("hello there"), "{}", ui.screen());

    ui.tap_text("tasks");
    assert!(ui.shows("Decisions"), "{}", ui.screen());
    ui.tap_text("tasks");
    assert!(!ui.shows("Decisions"), "{}", ui.screen());
    ui.keys("t");
    assert!(ui.shows("Decisions"), "{}", ui.screen());
    ui.keys("<esc>");
    assert!(
        !ui.shows("Decisions"),
        "esc closes the task pane over the conversation"
    );

    ui.tap_text("keys");
    assert!(ui.shows("Keys"), "{}", ui.screen());
    ui.keys("<esc>");
    assert!(ui.shows("write"), "{}", ui.screen());
}

#[test]
fn the_help_screen_lists_actions_from_the_table() {
    let mut ui = Ui::new(100, 60);
    ui.keys("<esc>?");
    for spec in botd_tui::ACTIONS.iter().take(10) {
        assert!(ui.shows(spec.description), "{}\n{}", spec.name, ui.screen());
    }
}

#[test]
fn vim_motions_scroll_the_conversation() {
    let mut ui = Ui::new(80, 12);
    let long = (1..=40)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut events = running("count");
    events.extend(reply(&long));
    ui.with_session(&events);
    ui.keys("<down><enter>");
    assert!(ui.shows("line 40"), "{}", ui.screen());
    ui.keys("5k");
    assert!(!ui.shows("line 40"), "{}", ui.screen());
    assert!(ui.shows("line 35"), "{}", ui.screen());
    ui.keys("gg");
    assert!(ui.shows("› count"), "{}", ui.screen());
    ui.keys("G");
    assert!(ui.shows("line 40"), "{}", ui.screen());
}

#[test]
fn the_composer_has_a_normal_mode_with_motions() {
    let mut ui = Ui::new(80, 12);
    ui.keys("<enter>hello world<esc>0x");
    assert!(ui.shows("› ello world"), "{}", ui.screen());
    ui.keys("A!<esc>");
    assert!(ui.shows("› ello world!"), "{}", ui.screen());
    // Esc in normal mode stays in the composer; the pane prefix leaves it.
    ui.keys("<esc>");
    assert_eq!(
        ui.model.focus,
        botd_tui::Focus::Composer(botd_tui::Mode::Normal)
    );
    ui.keys("<c-x>k");
    assert_eq!(ui.model.focus, botd_tui::Focus::Transcript);
}

#[test]
fn nothing_is_drawn_in_a_color_of_its_own() {
    let mut ui = Ui::new(120, 30);
    let mut events = running("list files");
    events.push(approval());
    ui.with_session(&events);
    let shell = &mut ui.shell.mirror.as_mut().unwrap().shell;
    shell.decisions.push(Decision {
        request: REQUEST,
        thread: THREAD,
        project: PROJECT,
        turn: TURN,
        details: match approval() {
            ThreadEvent::RequestOpened { details, .. } => details,
            _ => unreachable!(),
        },
        task: None,
        raised_at: Timestamp(0),
    });
    let mut colored = false;
    for keys in [
        "",
        "<down><enter>",
        "?",
        "<esc>p",
        "<esc>iabc<esc>v",
        "<c-x>",
    ] {
        ui.keys(keys);
        let terminal = ui.terminal();
        for cell in terminal.backend().buffer().content() {
            for color in [cell.fg, cell.bg] {
                assert!(
                    !matches!(color, Color::Rgb(..) | Color::Indexed(_)),
                    "{color:?} after {keys:?}"
                );
                colored |= color != Color::Reset;
            }
        }
    }
    assert!(colored, "the terminal's palette is used");
}

#[test]
fn no_color_draws_with_attributes_alone() {
    let mut ui = Ui::new(80, 20);
    ui.model.look.color = false;
    ui.with_session(&running("list files"));
    ui.keys("<down><enter>iabc<esc>v");
    for cell in ui.terminal().backend().buffer().content() {
        assert_eq!((cell.fg, cell.bg), (Color::Reset, Color::Reset));
    }
}

#[test]
fn at_forty_columns_a_prompt_keeps_every_action_in_the_bar() {
    let mut ui = Ui::new(40, 30);
    let mut events = running("list files");
    events.push(approval());
    ui.with_session(&events);
    ui.keys("<down><enter>");
    for entry in [
        "1 Allow",
        "2 Deny",
        "p sessions",
        "t tasks",
        "^c stop",
        "? keys",
        "q quit",
    ] {
        assert!(ui.shows(entry), "{entry} missing:\n{}", ui.screen());
    }
    ui.tap_text("? keys");
    assert!(
        ui.shows("Quit bot. The daemon and its"),
        "help wraps its descriptions at phone width:\n{}",
        ui.screen()
    );
}

fn option(id: &str, label: &str) -> RequestOption {
    RequestOption {
        id: id.to_owned(),
        label: label.to_owned(),
        description: None,
    }
}

fn decision(thread: ThreadId) -> Decision {
    Decision {
        request: REQUEST,
        thread,
        project: PROJECT,
        turn: TURN,
        details: match approval() {
            ThreadEvent::RequestOpened { details, .. } => details,
            _ => unreachable!(),
        },
        task: None,
        raised_at: Timestamp(0),
    }
}

#[test]
fn word_motions_keep_to_characters_after_a_wide_space() {
    // No-break, em and ideographic spaces are two and three bytes long.
    for space in ['\u{a0}', '\u{2003}', '\u{3000}'] {
        let mut ui = Ui::new(80, 12);
        ui.keys("<enter>");
        ui.send(Event::Paste(format!("a{space}bc{space}d")));
        ui.keys("<esc>bx");
        let text = |ui: &Ui| ui.model.draft().unwrap().text.clone();
        assert_eq!(text(&ui), format!("a{space}c{space}d"), "b then x");
        ui.keys("0wx");
        assert_eq!(text(&ui), format!("a{space}{space}d"), "w then x");
        ui.keys("$hx");
        assert_eq!(text(&ui), format!("a{space}d"), "$, h then x");
        ui.keys("Ae<esc>bbx");
        assert_eq!(text(&ui), format!("{space}de"), "b twice then x");
    }
}

#[test]
fn right_arrow_in_insert_mode_reaches_the_end_of_the_text() {
    let mut ui = Ui::new(80, 12);
    ui.keys("<enter>ab");
    let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
    ui.send(key(KeyCode::Left));
    ui.send(key(KeyCode::Left));
    ui.send(key(KeyCode::Right));
    ui.send(key(KeyCode::Right));
    ui.keys("c");
    assert_eq!(ui.model.draft().unwrap().text, "abc");
}

#[test]
fn with_two_open_prompts_only_the_one_the_keys_answer_has_numbers() {
    let mut ui = Ui::new(100, 40);
    ui.with_session(&running("x"));
    ui.keys("<down><enter>");
    let mut events = running("x");
    events.push(ThreadEvent::RequestOpened {
        turn: TURN,
        request: REQUEST,
        details: RequestDetails::Approval {
            action: ApprovalAction::Command,
            summary: "rm -rf build".to_owned(),
            options: vec![
                option("allow", "Allow"),
                option("suggestion0", "Always allow rm"),
                option("deny", "Deny"),
            ],
        },
    });
    events.push(ThreadEvent::RequestOpened {
        turn: TURN,
        request: SECOND,
        details: RequestDetails::Approval {
            action: ApprovalAction::Command,
            summary: "curl example.com".to_owned(),
            options: vec![option("allow", "Allow"), option("deny", "Deny")],
        },
    });
    ui.set_thread(&events, Vec::new());
    let screen = ui.screen();
    assert_eq!(screen.matches("Press a number").count(), 1, "{screen}");
    assert!(ui.shows("curl example.com"), "{screen}");
    assert!(ui.shows("Waiting for the request above."), "{screen}");
    assert!(
        !ui.shows("2 Deny"),
        "the second prompt has no numbers:\n{screen}"
    );
    let (_, hint) = ui.find("Press a number").unwrap();
    let (_, second) = ui.find("curl example.com").unwrap();
    assert!(
        hint < second,
        "the hint is under the first prompt:\n{screen}"
    );

    ui.keys("3");
    assert_eq!(
        ui.effects,
        [Effect::Send {
            thread: THREAD,
            command: Command::Answer {
                request: REQUEST,
                answer: RequestAnswer::Choose {
                    option: "deny".to_owned(),
                },
            },
        }]
    );
}

#[test]
fn a_number_key_answers_only_a_prompt_already_on_screen() {
    let mut ui = Ui::new(100, 30);
    ui.with_session(&running("x"));
    ui.keys("<down><enter>");
    let mut events = running("x");
    events.push(approval());
    ui.replace_thread(&events, Vec::new());
    ui.keys("1");
    assert_eq!(ui.effects, [], "the prompt was not drawn when 1 was read");
    ui.send(Event::Changed);
    ui.keys("1");
    assert_eq!(
        ui.effects,
        [Effect::Send {
            thread: THREAD,
            command: Command::Answer {
                request: REQUEST,
                answer: RequestAnswer::Choose {
                    option: "allow".to_owned(),
                },
            },
        }]
    );
}

#[test]
fn at_forty_columns_a_tap_on_a_decision_opens_its_session() {
    let mut ui = Ui::new(40, 20);
    ui.with_session(&running("say hi"));
    let shell = &mut ui.shell.mirror.as_mut().unwrap().shell;
    let mut other = shell.threads[0].clone();
    other.id = OTHER;
    other.title = "second".to_owned();
    shell.threads.push(other);
    shell.decisions.push(decision(THREAD));
    shell.decisions.push(decision(OTHER));
    ui.keys("<esc>t");
    ui.tap_text("! second");
    assert_eq!(ui.model.screen, Screen::Thread(OTHER), "{}", ui.screen());
    ui.keys("t");
    ui.tap_text("! say hi");
    assert_eq!(ui.model.screen, Screen::Thread(THREAD), "{}", ui.screen());
}

#[test]
fn a_message_that_fails_to_send_stays_in_the_composer() {
    let mut ui = Ui::new(100, 24);
    let mut events = running("say hi");
    events.extend(reply("hello there"));
    ui.with_session(&events);
    ui.keys("<down><enter>ithanks<enter>");
    assert_eq!(
        ui.effects,
        [Effect::Send {
            thread: THREAD,
            command: Command::Message("thanks".to_owned()),
        }]
    );
    ui.send(Event::Unsent {
        thread: THREAD,
        text: "thanks".to_owned(),
        reason: "sending the message: not connected".to_owned(),
    });
    assert_eq!(ui.model.draft().unwrap().text, "thanks");
    assert!(ui.shows("› thanks"), "{}", ui.screen());
    assert!(ui.shows("not connected"), "{}", ui.screen());
}

#[test]
fn a_composer_squeezed_to_one_row_still_draws() {
    for height in 0..12 {
        for width in [0, 1, 5, 40, 80] {
            let mut ui = Ui::new(width, height);
            ui.keys("<enter>hello");
            let _ = ui.screen();
            ui.keys("<esc>");
            let _ = ui.screen();
        }
    }
}

/// A new session's composer holding `text` in normal mode, the cursor on
/// its first character, after `keys`.
fn edited(text: &str, keys: &str) -> (String, usize) {
    let mut ui = Ui::new(80, 20);
    ui.keys("<enter>");
    ui.send(Event::Paste(text.to_owned()));
    ui.keys("<esc>gg0");
    ui.keys(keys);
    let draft = ui.model.draft().unwrap();
    (draft.text.clone(), draft.cursor)
}

#[test]
fn the_composer_speaks_vim() {
    let text = |keys| edited("one two three\nfour five\nsix", keys).0;
    assert_eq!(text("dd"), "four five\nsix");
    assert_eq!(text("2dd"), "six");
    assert_eq!(text("jdd"), "one two three\nsix");
    assert_eq!(text("dw"), "two three\nfour five\nsix");
    assert_eq!(text("2dw"), "three\nfour five\nsix");
    assert_eq!(
        text("wwdw"),
        "one two \nfour five\nsix",
        "dw stops at the line's end"
    );
    assert_eq!(text("cwuno<esc>"), "uno two three\nfour five\nsix");
    assert_eq!(text("wciwdos<esc>"), "one dos three\nfour five\nsix");
    assert_eq!(text("daw"), "two three\nfour five\nsix");
    assert_eq!(text("D"), "\nfour five\nsix");
    assert_eq!(text("wC2<esc>"), "one 2\nfour five\nsix");
    assert_eq!(text("x"), "ne two three\nfour five\nsix");
    assert_eq!(text("3x"), " two three\nfour five\nsix");
    assert_eq!(text("$X"), "one two thre\nfour five\nsix");
    assert_eq!(text("fwx"), "one to three\nfour five\nsix");
    assert_eq!(text("dtt"), "two three\nfour five\nsix");
    assert_eq!(text("J"), "one two three four five\nsix");
    assert_eq!(text("~~"), "ONe two three\nfour five\nsix");
    assert_eq!(text("rX"), "Xne two three\nfour five\nsix");
    assert_eq!(text("Szero<esc>"), "zero\nfour five\nsix");
    assert_eq!(text("ccnew<esc>"), "new\nfour five\nsix");
    assert_eq!(text("onext<esc>"), "one two three\nnext\nfour five\nsix");
    assert_eq!(text("Oprev<esc>"), "prev\none two three\nfour five\nsix");
    assert_eq!(text("yyjp"), "one two three\nfour five\none two three\nsix");
    assert_eq!(text("ywP"), "one one two three\nfour five\nsix");
    assert_eq!(text("ddGp"), "four five\nsix\none two three");
    assert_eq!(text("G$a!<esc>"), "one two three\nfour five\nsix!");
    assert_eq!(text("ddu"), "one two three\nfour five\nsix");
    assert_eq!(text("ddu<c-r>"), "four five\nsix");
    assert_eq!(
        text("Afoo<esc>u"),
        "one two three\nfour five\nsix",
        "an insert is one change"
    );
}

#[test]
fn visual_mode_selects_then_acts() {
    let text = |keys| edited("one two three\nfour five\nsix", keys).0;
    assert_eq!(text("vwd"), "wo three\nfour five\nsix");
    assert_eq!(text("veyP"), "oneone two three\nfour five\nsix");
    assert_eq!(text("Vjd"), "six");
    assert_eq!(text("wviwcX<esc>"), "one X three\nfour five\nsix");
    assert_eq!(text("v$~"), "ONE TWO THREE\nfour five\nsix");
    assert_eq!(
        text("lvlo<esc>"),
        "one two three\nfour five\nsix",
        "o and esc change nothing"
    );
    assert_eq!(text("VjJ"), "one two three four five\nsix");
}

#[test]
fn text_objects_reach_brackets_and_quotes() {
    let text = |keys| edited("say(\"hi there\", (1, 2))", keys).0;
    assert_eq!(text("fhdi\""), "say(\"\", (1, 2))");
    assert_eq!(text("fhda\""), "say(, (1, 2))");
    assert_eq!(text("f1di("), "say(\"hi there\", ())");
    assert_eq!(text("fhdib"), "say()");
    assert_eq!(text("f1va(d"), "say(\"hi there\", )");
}

#[test]
fn shift_enter_and_alt_enter_start_a_new_line() {
    let mut ui = Ui::new(80, 20);
    ui.keys("<enter>one<s-enter>two<a-enter>three<c-j>four");
    assert_eq!(ui.model.draft().unwrap().text, "one\ntwo\nthree\nfour");
    assert!(ui.effects.is_empty(), "nothing was sent");
    ui.keys("<enter>");
    assert!(
        matches!(&ui.effects[..], [Effect::Start { prompt, .. }] if prompt == "one\ntwo\nthree\nfour")
    );
}

#[test]
fn the_pane_prefix_moves_focus_by_direction() {
    use botd_tui::{Focus, Mode};
    let mut ui = Ui::new(120, 30);
    ui.with_session(&running("list files"));
    ui.keys("<down><enter>");
    assert_eq!(ui.model.focus, Focus::Transcript);
    ui.keys("<c-x>");
    assert!(
        ui.shows("^X PANES"),
        "the armed prefix shows:\n{}",
        ui.screen()
    );
    assert!(
        ui.shows("l right"),
        "the bar lists the pane keys:\n{}",
        ui.screen()
    );
    ui.keys("l");
    assert_eq!(ui.model.focus, Focus::Side);
    assert!(!ui.shows("^X PANES"), "the prefix is one key long");
    ui.keys("<c-x>h");
    assert_eq!(ui.model.focus, Focus::Transcript);
    ui.keys("<c-x>j");
    assert_eq!(ui.model.focus, Focus::Composer(Mode::Insert));
    ui.keys("hi<c-x>k");
    assert_eq!(ui.model.focus, Focus::Transcript);
    assert_eq!(ui.model.draft().unwrap().text, "hi", "the draft stays");
    ui.keys("<c-x>z");
    assert!(!ui.model.panes, "a key the prefix does not bind leaves it");
    assert_eq!(ui.model.focus, Focus::Transcript);
    ui.keys("<c-x>p");
    assert!(ui.shows("Sessions"), "{}", ui.screen());
    ui.keys("<esc><c-x>q");
    assert!(ui.model.quit);
}

#[test]
fn at_forty_columns_the_pane_prefix_opens_the_task_pane() {
    use botd_tui::Focus;
    let mut ui = Ui::new(40, 30);
    ui.with_session(&running("list files"));
    ui.keys("<down><enter><c-x>l");
    assert_eq!(ui.model.focus, Focus::Side);
    assert!(ui.shows("conversation"), "{}", ui.screen());
    ui.keys("<c-x>h");
    assert_eq!(ui.model.focus, Focus::Transcript);
    assert!(!ui.shows("conversation"), "{}", ui.screen());
}

#[test]
fn the_focused_pane_is_drawn_in_the_accent_color() {
    let mut ui = Ui::new(100, 20);
    ui.with_session(&running("list files"));
    ui.keys("<down><enter>");
    let corner = |ui: &Ui, x: u16, y: u16| ui.terminal().backend().buffer()[(x, y)].fg;
    assert_eq!(corner(&ui, 0, 0), Color::Cyan, "the conversation has focus");
    let composer_top = ui.find("press i to write").unwrap().1 - 1;
    assert_ne!(corner(&ui, 0, composer_top), Color::Cyan);
    ui.keys("i");
    assert_eq!(corner(&ui, 0, 0), Color::DarkGray);
    assert_eq!(
        corner(&ui, 0, composer_top),
        Color::Cyan,
        "the composer has focus"
    );
    assert!(ui.shows("INSERT"));
}

#[test]
fn the_border_style_comes_from_the_look() {
    use botd_config::value::Border;
    for (border, corner) in [
        (Border::Rounded, "╭"),
        (Border::Plain, "┌"),
        (Border::Thick, "┏"),
        (Border::Double, "╔"),
        (Border::None, " "),
    ] {
        let mut ui = Ui::new(80, 20);
        ui.model.look.border = border;
        ui.with_session(&running("list files"));
        ui.keys("<down><enter>");
        assert_eq!(
            ui.rows()[0].chars().next().unwrap().to_string(),
            corner,
            "{border:?}"
        );
        assert!(
            ui.shows("say hi"),
            "the title stays on the edge:\n{}",
            ui.screen()
        );
        if border == Border::None {
            let lines = ["─", "│", "╭", "┌"];
            assert!(
                !lines.iter().any(|l| ui.shows(l)),
                "no lines:\n{}",
                ui.screen()
            );
        }
    }
}

#[test]
fn review_findings_behave_as_vim() {
    let text = |t: &str, keys| edited(t, keys).0;
    let cursor = |t: &str, keys| edited(t, keys).1;
    // ~ on a letter whose other case is shorter keeps the cursor on a character.
    assert_eq!(text("\u{2126}é", "~"), "ωé");
    assert_eq!(cursor("\u{212A}éé", "~"), 1);
    // cw on a word's last character changes only that character.
    assert_eq!(text("foo bar", "llcwX<esc>"), "foX bar");
    assert_eq!(text("a b c", "cwX<esc>"), "X b c");
    // d$ and y$ on an empty line take nothing.
    assert_eq!(text("a\n\nb", "jd$"), "a\n\nb");
    assert_eq!(text("a\n\nb", "jy$P"), "a\n\nb");
    // j and k remember the column, and $ sticks to line ends.
    assert_eq!(cursor("hello\nhi\nworld", "4ljj"), 13);
    assert_eq!(cursor("hello\nhi\nworld wide", "$jj"), 18);
    // 1G is the first line.
    assert_eq!(cursor("a\nb\nc", "G1G"), 0);
    // A count of lines past the end takes the lines that are there.
    assert_eq!(text("a\nb\nc", "j5dd"), "a");
    // J after trailing space adds no second space.
    assert_eq!(text("a \nb", "J"), "a b");
}

#[test]
fn the_pane_prefix_works_after_a_half_typed_command() {
    let mut ui = Ui::new(80, 20);
    ui.keys("<enter>abc<esc>g<c-x>");
    assert!(ui.model.panes);
}

#[test]
fn a_selection_survives_a_message_put_back() {
    let mut ui = Ui::new(80, 20);
    ui.with_session(&running("list files"));
    ui.keys("<down><enter>iabc<esc>0lv");
    ui.send(Event::Unsent {
        thread: THREAD,
        text: "é".to_owned(),
        reason: "offline".to_owned(),
    });
    ui.keys("y");
    assert_eq!(ui.model.register.text, "b");
}

/// A session at work: two subagents, one done and one running, and a
/// command in flight.
fn with_agents(ui: &mut Ui) {
    let tool = |n: u128, name: &str, description: &str, done: bool| ThreadEvent::ItemRecorded {
        turn: TURN,
        item: ItemId::from_u128(n),
        content: HarnessContent::Tool {
            name: name.to_owned(),
            input: serde_json::json!({
                "description": description,
                "subagent_type": "Explore",
                "prompt": format!("Find out: {description}"),
            }),
        },
        outcome: done.then(|| ItemOutcome {
            status: ClosedStatus::Completed,
            result: Some(botd_client::domain::ItemResult::Tool {
                output: serde_json::json!("The login form posts to /session."),
                is_error: false,
            }),
        }),
    };
    let mut events = running("fix the login page");
    events.push(tool(3, "Task", "Map the auth code", true));
    events.push(tool(4, "Agent", "Review the form", false));
    events.push(ThreadEvent::ItemRecorded {
        turn: TURN,
        item: ItemId::from_u128(5),
        content: HarnessContent::Command {
            command: "cargo test -p web".to_owned(),
        },
        outcome: None,
    });
    ui.with_session(&events);
}

#[test]
fn the_task_pane_shows_a_card_with_its_thread_tree() {
    let mut ui = Ui::new(110, 24);
    with_agents(&mut ui);
    ui.keys("<down><enter>");
    assert!(ui.shows("⠋ say hi"), "{}", ui.screen());
    assert!(ui.shows("$ cargo test -p web"), "{}", ui.screen());
    assert!(ui.shows("⠋ conversation"), "{}", ui.screen());
    assert!(ui.shows("├ ✓ Map the auth code"), "{}", ui.screen());
    assert!(ui.shows("└ ⠋ Review the form"), "{}", ui.screen());
    ui.send(Event::Tick);
    assert!(ui.shows("⠙ say hi"), "the spinner turns: {}", ui.screen());
    assert!(ui.shows("✓ Map the auth code"), "done stays still");
}

#[test]
fn a_task_folds_and_opens_its_menu_details_and_threads() {
    use botd_tui::{Focus, Overlay};
    let mut ui = Ui::new(110, 24);
    with_agents(&mut ui);
    ui.keys("<down><enter><c-x>lj");
    assert_eq!(ui.model.focus, Focus::Side);
    assert!(ui.shows("2 of 2") || ui.shows("1 of 1"), "{}", ui.screen());
    ui.keys("h");
    assert!(ui.shows("▸ 3 threads"), "{}", ui.screen());
    assert!(!ui.shows("├ ✓ Map the auth code"), "{}", ui.screen());
    ui.keys("l");
    assert!(ui.shows("├ ✓ Map the auth code"), "{}", ui.screen());

    ui.keys("<enter>");
    assert!(
        matches!(ui.model.overlay, Some(Overlay::Task { .. })),
        "{}",
        ui.screen()
    );
    assert!(ui.shows("d Details"), "{}", ui.screen());
    assert!(ui.shows("c Chat"), "{}", ui.screen());
    ui.keys("jjj<enter>");
    assert!(ui.shows("Find out: Map the auth code"), "{}", ui.screen());
    assert!(
        ui.shows("The login form posts to /session."),
        "{}",
        ui.screen()
    );
    ui.keys("<esc>d");
    assert!(ui.shows("Changed files"), "{}", ui.screen());
    assert!(ui.shows("Threads"), "{}", ui.screen());
    ui.keys("c");
    assert_eq!(ui.model.overlay, None);
    assert_eq!(ui.model.focus, Focus::Composer(botd_tui::Mode::Insert));
}

#[test]
fn a_tap_on_a_thread_in_the_tree_opens_it() {
    let mut ui = Ui::new(110, 24);
    with_agents(&mut ui);
    ui.keys("<down><enter>");
    ui.tap_text("Review the form");
    assert!(ui.shows("Find out: Review the form"), "{}", ui.screen());
    ui.keys("<esc>");
    ui.tap_text("say hi");
    assert!(
        ui.shows("d Details"),
        "a tap on a card opens its menu: {}",
        ui.screen()
    );
}

#[test]
fn the_options_bar_draws_keys_without_a_background() {
    use ratatui::style::Modifier;
    let mut ui = Ui::new(100, 24);
    ui.with_session(&running("say hi"));
    ui.keys("<down><enter>");
    let buffer = ui.terminal().backend().buffer().clone();
    let bar = buffer.area.height - 1;
    for x in 0..buffer.area.width {
        let cell = &buffer[(x, bar)];
        assert!(
            !cell.modifier.contains(Modifier::REVERSED),
            "reversed key at {x}"
        );
        assert_eq!(cell.bg, Color::Reset, "a background at {x}");
    }
}

#[test]
fn relaxed_spaces_the_panes_and_compact_draws_one_line_between_them() {
    use botd_config::value::{Border, Panes};
    let mut ui = Ui::new(100, 24);
    ui.with_session(&running("say hi"));
    ui.keys("<down><enter>");
    ui.model.look = botd_tui::Look {
        border: Border::Plain,
        panes: Panes::Relaxed,
        color: true,
    };
    let rows = ui.rows();
    assert!(
        rows[0].trim().is_empty(),
        "a blank row above the panes: {}",
        ui.screen()
    );
    assert!(rows[1].starts_with(" ┌"), "{}", ui.screen());
    ui.model.look.panes = Panes::Compact;
    let rows = ui.rows();
    assert!(rows[0].starts_with(" say hi · demo ──"), "{}", ui.screen());
    let divider = rows.iter().position(|r| r.contains("› press i")).unwrap() - 1;
    assert!(
        rows[divider].starts_with("────"),
        "one line above the composer: {}",
        ui.screen()
    );
    assert!(
        rows[1].contains(" │ Decisions"),
        "one line left of the tasks: {}",
        ui.screen()
    );
}

#[test]
fn review_findings_on_the_task_pane() {
    use botd_config::value::{Border, Panes};
    use botd_tui::{Overlay, Target};
    // A compact tap lands on the row drawn, focused or not.
    let mut ui = Ui::new(110, 10);
    ui.model.look = botd_tui::Look {
        border: Border::Rounded,
        panes: Panes::Compact,
        color: true,
    };
    with_agents(&mut ui);
    ui.keys("<down><enter>");
    ui.tap_text("Map the auth code");
    assert!(
        matches!(ui.model.overlay, Some(Overlay::Details { target: Target::Agent { item, .. }, .. }) if item == ItemId::from_u128(3)),
        "{}",
        ui.screen()
    );

    // A tap on the pane's edge opens nothing hidden below it.
    let mut ui = Ui::new(110, 6);
    with_agents(&mut ui);
    ui.keys("<down><enter>");
    ui.tap(105, 4);
    assert_eq!(ui.model.overlay, None, "{}", ui.screen());

    // A decision arriving leaves the selection on its task.
    let mut ui = Ui::new(110, 24);
    with_agents(&mut ui);
    ui.keys("<down><enter><c-x>l");
    let shell = &mut ui.shell.mirror.as_mut().unwrap().shell;
    shell.decisions.push(decision(THREAD));
    ui.send(Event::Changed);
    ui.keys("d");
    assert!(
        matches!(ui.model.overlay, Some(Overlay::Details { .. })),
        "{}",
        ui.screen()
    );
}

#[test]
fn the_command_palette_finds_and_runs_any_command() {
    let mut ui = Ui::new(100, 30);
    ui.with_session(&running("say hi"));
    ui.keys("<down><enter><c-x>P");
    assert!(ui.shows("Commands"), "{}", ui.screen());
    assert!(ui.shows("Show or hide the task pane."), "{}", ui.screen());
    assert!(ui.shows("Interrupt the running turn."), "{}", ui.screen());
    ui.keys("keys");
    assert!(
        !ui.shows("Interrupt the running turn."),
        "the query filters: {}",
        ui.screen()
    );
    ui.keys("<enter>");
    assert!(ui.shows("Keys"), "running a command: {}", ui.screen());

    // p switches; P lists commands.
    ui.keys("<esc><c-x>p");
    assert!(ui.shows("Sessions"), "{}", ui.screen());
    ui.keys("<esc><c-x>P");
    ui.keys("stop<enter>");
    assert!(
        ui.effects.iter().any(|e| matches!(
            e,
            Effect::Send {
                command: Command::Interrupt(_),
                ..
            }
        )),
        "a palette command's effects run: {:?}",
        ui.effects
    );
}

#[test]
fn the_conversation_shows_the_threads_its_agent_started_as_a_tree() {
    let mut ui = Ui::new(110, 24);
    with_agents(&mut ui);
    ui.keys("<down><enter>");
    assert!(ui.shows("⑂ started 2 threads"), "{}", ui.screen());
    assert!(
        ui.shows("├ ● Map the auth code  Explore"),
        "{}",
        ui.screen()
    );
    assert!(
        ui.shows("│   ⎿ The login form posts to /session."),
        "{}",
        ui.screen()
    );
    assert!(ui.shows("└ … Review the form  Explore"), "{}", ui.screen());
}

/// A bot, chief, whose standing thread is the session's thread, with a
/// task that has two workers, one started by the other, a subtask with a
/// worker of its own, and a finished task.
fn with_bot_tasks(ui: &mut Ui) {
    use botd_client::domain::{BotId, TaskId, TaskPhase};
    use botd_client::protocol::{BotSummary, TaskSummary};
    let bot = BotId::from_u128(70);
    let task =
        |n: u128, title: &str, phase: TaskPhase, doing: Option<&str>, parent: Option<u128>| {
            TaskSummary {
                after: Vec::new(),
                waiting_on: Vec::new(),
                id: TaskId::from_u128(n),
                bot,
                title: title.to_owned(),
                phase,
                doing: doing.map(str::to_owned),
                parent: parent.map(TaskId::from_u128),
                project: Some(PROJECT),
                open_decisions: 0,
                needs_user: false,
                threads: Vec::new(),
                created_at: Timestamp(0),
                updated_at: Timestamp(i64::try_from(n).unwrap()),
            }
        };
    ui.with_session(&running("plan the week"));
    let shell = &mut ui.shell.mirror.as_mut().unwrap().shell;
    shell.threads[0].bot = Some(bot);
    "chief".clone_into(&mut shell.threads[0].title);
    shell.bots = vec![BotSummary {
        id: bot,
        name: "chief".to_owned(),
        description: String::new(),
        standing_thread: Some(THREAD),
    }];
    let worker = |n: u128, title: &str, task: u128, parent: ThreadId| {
        let mut t = shell_thread(title);
        t.id = ThreadId::from_u128(n);
        t.bot = Some(bot);
        t.task = Some(TaskId::from_u128(task));
        t.parent = Some(parent);
        t
    };
    let w1 = worker(81, "Read the login code", 90, THREAD);
    let w2 = worker(82, "Write the fix", 90, ThreadId::from_u128(81));
    let w3 = worker(83, "Draft the release note", 91, THREAD);
    shell.threads.extend([w1, w2, w3]);
    let mut fix = task(
        90,
        "Fix the login page",
        TaskPhase::Working,
        Some("running the tests"),
        None,
    );
    fix.threads = vec![ThreadId::from_u128(81), ThreadId::from_u128(82)];
    let mut note = task(91, "Release note", TaskPhase::Working, None, Some(90));
    note.threads = vec![ThreadId::from_u128(83)];
    shell.tasks = vec![
        fix,
        note,
        task(92, "Tidy the docs", TaskPhase::Done, None, None),
    ];
    ui.send(Event::Changed);
}

fn shell_thread(title: &str) -> ThreadSummary {
    ThreadSummary {
        id: THREAD,
        project: PROJECT,
        title: title.to_owned(),
        profile: profile(),
        model: model_selection(),
        permission_mode: PermissionMode::ApprovalRequired,
        tools: botd_client::domain::Tools::all(),
        origin: botd_client::domain::ThreadOrigin::Session,
        bot: None,
        task: None,
        parent: None,
        status: ThreadStatus::Running,
        archived: false,
        turns: 1,
        queued_turns: 0,
        open_decisions: 0,
        created_at: Timestamp(0),
        last_activity_at: Timestamp(0),
    }
}

#[test]
fn a_bot_shows_its_tasks_with_their_workers_and_subtasks() {
    let mut ui = Ui::new(120, 30);
    with_bot_tasks(&mut ui);
    ui.keys("<down><enter>");
    let screen = ui.screen();
    assert!(screen.contains("⠋ Fix the login page"), "{screen}");
    assert!(screen.contains("running the tests"), "{screen}");
    assert!(screen.contains("⠋ Read the login code"), "{screen}");
    assert!(
        screen.contains("└ ⠋ Write the fix"),
        "a worker under the one that started it: {screen}"
    );
    assert!(screen.contains("⠋ subtask: Release note"), "{screen}");
    assert!(screen.contains("└ ⠋ Draft the release"), "{screen}");
    assert!(
        screen.contains("✓ Tidy the docs"),
        "a finished task stays below: {screen}"
    );
}

#[test]
fn a_bot_task_opens_its_menu_threads_and_subtasks() {
    use botd_tui::{CardId, Overlay};
    let mut ui = Ui::new(120, 30);
    with_bot_tasks(&mut ui);
    ui.keys("<down><enter><c-x>l<enter>");
    assert!(ui.shows("d Details"), "{}", ui.screen());
    ui.keys("d");
    assert!(ui.shows("bot     chief"), "{}", ui.screen());
    assert!(ui.shows("doing   running the tests"), "{}", ui.screen());
    ui.keys("<esc><enter>");
    // Details, Chat, then the first worker.
    ui.keys("jj<enter>");
    assert_eq!(ui.model.screen, Screen::Thread(ThreadId::from_u128(81)));
    ui.tap_text("subtask: Release note");
    assert!(
        matches!(
            ui.model.overlay,
            Some(Overlay::Task {
                card: CardId::Task(_),
                ..
            })
        ),
        "{}",
        ui.screen()
    );
    ui.keys("c");
    assert_eq!(
        ui.model.screen,
        Screen::Thread(ThreadId::from_u128(83)),
        "a subtask's chat is its worker"
    );
}

#[test]
fn the_chat_shows_the_workers_tasks_and_threads_a_bot_reached() {
    let mut ui = Ui::new(110, 24);
    let call = |n: u128, name: &str, input: serde_json::Value| ThreadEvent::ItemRecorded {
        turn: TURN,
        item: ItemId::from_u128(n),
        content: HarnessContent::Tool {
            name: name.to_owned(),
            input,
        },
        outcome: Some(ItemOutcome {
            status: ClosedStatus::Completed,
            result: Some(botd_client::domain::ItemResult::Tool {
                output: serde_json::json!("{\"thread\":\"x\"}"),
                is_error: false,
            }),
        }),
    };
    let mut events = running("plan the week");
    events.push(call(
        3,
        "mcp__botd__start_worker",
        serde_json::json!({"title": "Read the login code", "prompt": "Read it"}),
    ));
    events.push(call(
        4,
        "mcp__botd__create_subtask",
        serde_json::json!({"parent": "p", "title": "Release note", "brief": "b"}),
    ));
    events.push(call(
        5,
        "mcp__botd__message_thread",
        serde_json::json!({"thread": "t", "text": "Also check the logout page"}),
    ));
    ui.with_session(&events);
    ui.keys("<down><enter>");
    let screen = ui.screen();
    assert!(screen.contains("⑂ reached 3 threads and tasks"), "{screen}");
    assert!(
        screen.contains("├ ● started Read the login code"),
        "{screen}"
    );
    assert!(screen.contains("├ ● filed Release note"), "{screen}");
    assert!(
        screen.contains("└ ● messaged Also check the logout page"),
        "{screen}"
    );
    assert!(
        !screen.contains("{\"thread\""),
        "a tool's own answer stays out: {screen}"
    );
}

fn raised(n: u128, thread: ThreadId, kind: DecisionKind, question: &str, at: i64) -> AgentDecision {
    let options = if kind == DecisionKind::Question {
        vec!["ship it".to_owned(), "wait".to_owned()]
    } else {
        Vec::new()
    };
    AgentDecision {
        decision: DecisionId::from_u128(n),
        thread,
        project: PROJECT,
        task: None,
        kind,
        question: question.to_owned(),
        options,
        raised_at: Timestamp(at),
    }
}

#[test]
fn the_queue_holds_agent_questions_and_attention_items_oldest_first() {
    let mut ui = Ui::new(120, 30);
    ui.with_session(&running("say hi"));
    let shell = &mut ui.shell.mirror.as_mut().unwrap().shell;
    let mut request = decision(THREAD);
    request.raised_at = Timestamp(2_000);
    shell.decisions.push(request);
    shell.agent_decisions.push(raised(
        1,
        THREAD,
        DecisionKind::Attention {
            cause: Attention::MemoryUnreachable,
        },
        "",
        3_000,
    ));
    shell.agent_decisions.push(raised(
        2,
        THREAD,
        DecisionKind::Question,
        "Ship the release?",
        1_000,
    ));
    let screen = ui.screen();
    let at = |text: &str| {
        screen
            .find(text)
            .unwrap_or_else(|| panic!("{text}:\n{screen}"))
    };
    assert!(at("? Ship the release?") < at("! say hi"), "{screen}");
    assert!(at("! say hi") < at("! memory unreachable"), "{screen}");
}

#[test]
fn an_agent_question_is_answered_from_the_composer_by_option_or_words() {
    let mut ui = Ui::new(120, 30);
    ui.with_session(&running("say hi"));
    let shell = &mut ui.shell.mirror.as_mut().unwrap().shell;
    shell.agent_decisions.push(raised(
        2,
        THREAD,
        DecisionKind::Question,
        "Ship the release?",
        1_000,
    ));
    // Enter on the question opens its thread with the composer answering.
    ui.keys("<down><enter><c-x>l<enter>");
    assert_eq!(ui.model.screen, Screen::Thread(THREAD));
    assert!(
        ui.shows("? Ship the release?  1 ship it · 2 wait"),
        "{}",
        ui.screen()
    );
    ui.keys("2<enter>");
    assert_eq!(
        ui.effects,
        [Effect::Send {
            thread: THREAD,
            command: Command::Decide {
                decision: DecisionId::from_u128(2),
                answer: DecisionAnswer::Choose {
                    option: "wait".to_owned()
                },
            },
        }]
    );
    // One answer only: the next message is a message.
    ui.keys("again<enter>");
    assert_eq!(
        ui.effects[1],
        Effect::Send {
            thread: THREAD,
            command: Command::Message("again".to_owned()),
        }
    );
    // Words of the person's own are an answer too.
    ui.keys("<esc><c-x>l<enter>after the tests<enter>");
    assert_eq!(
        ui.effects[2],
        Effect::Send {
            thread: THREAD,
            command: Command::Decide {
                decision: DecisionId::from_u128(2),
                answer: DecisionAnswer::Text {
                    text: "after the tests".to_owned()
                },
            },
        }
    );
}

#[test]
fn a_tool_opens_in_the_threads_folder_only_where_it_can_run() {
    use botd_tui::{Folder, Launch, Tools};
    let mut ui = Ui::new(120, 30);
    let mut events = running("say hi");
    events.push(ThreadEvent::ItemRecorded {
        turn: TURN,
        item: ItemId::from_u128(3),
        content: HarnessContent::FileChange {
            files: vec![botd_client::domain::FileChange {
                path: format!("{HOME}/notes/plan's.md"),
                change: botd_client::domain::FileChangeKind::Modify,
            }],
        },
        outcome: None,
    });
    ui.with_session(&events);
    ui.keys("<down><enter>");
    ui.keys("<c-x>");
    assert!(!ui.shows("git"), "no tool is set: {}", ui.screen());
    ui.keys("<esc>");

    ui.model.tools = Tools {
        diff: Some("git diff {base} | ydiff -s".to_owned()),
        git: Some("lazygit".to_owned()),
        markdown: Some("leaf --watch {file}".to_owned()),
        files: None,
        browser: None,
    };
    let root = ui.shell.mirror.as_ref().unwrap().shell.projects[0]
        .root
        .clone();
    ui.model.folders.insert(root.clone(), Folder::Plain);
    ui.keys("<c-x>");
    assert!(ui.shows("diff"), "{}", ui.screen());
    assert!(!ui.shows("git "), "git needs a repository: {}", ui.screen());
    assert!(ui.shows("markdown"), "{}", ui.screen());
    ui.keys("<esc>");

    ui.model.folders.insert(root.clone(), Folder::Git);
    ui.keys("<c-x>g");
    assert_eq!(
        ui.effects,
        [Effect::Tool(Launch {
            command: "lazygit".to_owned(),
            folder: root.clone(),
        })]
    );
    ui.keys("<c-x>d");
    assert_eq!(
        ui.effects[1],
        Effect::Tool(Launch {
            command: "git diff HEAD | ydiff -s".to_owned(),
            folder: root.clone(),
        })
    );
    ui.keys("<c-x>Prepository");
    assert!(
        ui.shows("tools.git"),
        "the palette finds it: {}",
        ui.screen()
    );
    ui.keys("<esc>");

    // A tool that takes {file} asks for one: a changed file or a typed path.
    ui.keys("<c-x>m");
    assert!(ui.shows(" Files "), "{}", ui.screen());
    assert!(ui.shows("notes/plan's.md"), "{}", ui.screen());
    ui.keys("<enter>");
    assert_eq!(
        ui.effects[2],
        Effect::Tool(Launch {
            command: r"leaf --watch 'notes/plan'\''s.md'".to_owned(),
            folder: root.clone(),
        })
    );
    ui.keys("<c-x>mREADME.md<enter>");
    assert_eq!(
        ui.effects[3],
        Effect::Tool(Launch {
            command: "leaf --watch 'README.md'".to_owned(),
            folder: root.clone(),
        })
    );

    // A folder that is not on this machine has no tools.
    ui.model.folders.insert(root, Folder::Absent);
    ui.keys("<c-x>g<c-x>m");
    assert_eq!(ui.effects.len(), 4, "{:?}", ui.effects);
    assert_eq!(ui.model.overlay, None);
}

#[test]
fn the_browser_opens_a_link_from_the_thread_even_when_its_folder_is_elsewhere() {
    use botd_tui::{Folder, Launch, Tools};
    let mut ui = Ui::new(120, 30);
    let mut events = running("say hi");
    events.push(ThreadEvent::ItemRecorded {
        turn: TURN,
        item: ItemId::from_u128(3),
        content: HarnessContent::AssistantMessage {
            text: "The fix is in [the PR](https://github.com/o/r/pull/9). See https://botd.sh/x."
                .to_owned(),
        },
        outcome: None,
    });
    ui.with_session(&events);
    ui.keys("<down><enter>");
    ui.model.tools = Tools {
        browser: Some("carbonyl {url}".to_owned()),
        ..Tools::default()
    };
    let root = ui.shell.mirror.as_ref().unwrap().shell.projects[0]
        .root
        .clone();
    ui.model.folders.insert(root, Folder::Absent);
    ui.keys("<c-x>b");
    assert!(ui.shows(" Links "), "{}", ui.screen());
    assert!(ui.shows("https://github.com/o/r/pull/9"), "{}", ui.screen());
    ui.keys("<down><enter>");
    assert_eq!(
        ui.effects,
        [Effect::Tool(Launch {
            command: "carbonyl 'https://botd.sh/x'".to_owned(),
            folder: ui.model.home.clone(),
        })]
    );
}

#[test]
fn under_rex_the_picker_opens_a_session_in_a_new_tab() {
    let mut ui = Ui::new(120, 30);
    ui.with_session(&running("say hi"));
    ui.model.host = Host::Rex;
    assert!(ui.shows("new tab"), "{}", ui.screen());
    ui.keys("<down><c-t>");
    assert_eq!(
        ui.effects,
        [Effect::NewTab(vec![
            "bot".to_owned(),
            "attach".to_owned(),
            "--thread".to_owned(),
            THREAD.to_string(),
        ])]
    );
    assert_eq!(ui.model.overlay, None);
    assert_eq!(ui.model.screen, Screen::Empty, "this tab stays as it was");

    // Without Rex the same key opens it here.
    ui.model.host = Host::Plain;
    ui.keys("p");
    assert!(!ui.shows("new tab"), "{}", ui.screen());
    ui.keys("<down><c-t>");
    assert_eq!(ui.effects.len(), 1);
    assert_eq!(ui.model.screen, Screen::Thread(THREAD));
}

#[test]
fn the_terminal_hears_the_tab_name_status_and_resume_command() {
    let mut ui = Ui::new(120, 30);
    ui.with_session(&running("say hi"));
    ui.keys("<down><enter>");
    let shell = &mut ui.shell.mirror.as_mut().unwrap().shell;
    shell.threads[0].status = ThreadStatus::Waiting;
    shell.decisions.push(decision(THREAD));
    let wanted = ui.wanted();
    assert_eq!(wanted.tab.as_deref(), Some("say hi"));
    assert_eq!(
        wanted.resume,
        Some(vec![
            "bot".to_owned(),
            "attach".to_owned(),
            "--thread".to_owned(),
            THREAD.to_string(),
        ])
    );
    let title = "c2F5IGhp"; // "say hi"
    assert_eq!(
        wanted.status[0],
        format!("state=blocked:kind=permission:app=bot:title={title}")
    );
    let child = format!(
        "state=blocked:kind=permission:id=decision/{}:app=bot:title={title}:msg=",
        REQUEST.to_string().replace('-', "")
    );
    assert!(wanted.status[1].starts_with(&child), "{}", wanted.status[1]);
    assert_eq!(wanted.status.len(), 2);
}

#[test]
fn a_notification_from_the_server_shows_in_the_options_bar_until_a_key() {
    let mut ui = Ui::new(120, 30);
    ui.with_session(&running("say hi"));
    let notification = serde_json::from_str(
        r#"{"event":"decision","at":1780308001123,"title":"scout needs your answer","bot":"scout"}"#,
    )
    .expect("a notification");
    ui.send(Event::Notified(notification));
    assert!(
        ui.shows("scout: scout needs your answer"),
        "{}",
        ui.screen()
    );
    ui.keys("<esc>");
    assert!(!ui.shows("scout needs your answer"), "{}", ui.screen());
}

/// A task that comes after another says on its card what it waits on, and
/// its details list what it comes after.
#[test]
fn a_task_card_says_what_it_waits_on() {
    use botd_client::domain::{OrderKind, TaskId, TaskLink};
    let mut ui = Ui::new(110, 30);
    with_bot_tasks(&mut ui);
    let shell = &mut ui.shell.mirror.as_mut().unwrap().shell;
    let link = TaskLink {
        task: TaskId::from_u128(90),
        kind: OrderKind::FinishAfter,
    };
    let mut stacked = shell.tasks[0].clone();
    stacked.id = TaskId::from_u128(93);
    "Stack the second PR".clone_into(&mut stacked.title);
    stacked.threads = Vec::new();
    stacked.after = vec![link];
    stacked.waiting_on = vec![link];
    shell.tasks.push(stacked);
    ui.send(Event::Changed);
    ui.keys("<down><enter>");
    assert!(ui.shows("waits to finish on Fix"), "{}", ui.screen());
    assert!(ui.shows("running the tests"), "{}", ui.screen());
}
