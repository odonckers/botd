//! What the TUI does with a notification the server pushes, as
//! `[notifications]` says.

use botd_client::domain::NotifiedEvent;
use botd_client::protocol::Notification;

/// The `[notifications]` table, read at start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notices {
    pub events: Vec<NotifiedEvent>,
    pub bell: bool,
    pub desktop: bool,
    /// Tell the server which thread is on screen, so it skips that one.
    pub skip_when_visible: bool,
}

impl Notices {
    pub fn from_config(config: &botd_config::schema::Notifications) -> Self {
        Self {
            events: config.events.clone(),
            bell: config.bell,
            desktop: config.desktop,
            skip_when_visible: config.skip_when_visible,
        }
    }

    pub fn wants(&self, notification: &Notification) -> bool {
        self.events.contains(&notification.event)
    }
}

/// The one line the options bar shows for `notification`.
pub fn line(notification: &Notification) -> String {
    match &notification.bot {
        Some(bot) => format!("{bot}: {}", notification.title),
        None => notification.title.clone(),
    }
}

/// The command that shows `notification` on the desktop, or `None` where
/// the system has no notifier botd knows.
pub fn desktop(notification: &Notification) -> Option<Vec<String>> {
    let title = line(notification);
    let body = notification
        .detail
        .clone()
        .or_else(|| notification.ask.as_ref().map(|a| a.question().to_owned()))
        .unwrap_or_default();
    if cfg!(target_os = "macos") {
        let script = format!(
            "display notification {} with title {}",
            apple_string(&body),
            apple_string(&title)
        );
        Some(vec!["osascript".into(), "-e".into(), script])
    } else if cfg!(unix) {
        Some(vec![
            "notify-send".into(),
            "--app-name=bot".into(),
            title,
            body,
        ])
    } else {
        None
    }
}

/// `text` as a quoted string in Apple's script language.
fn apple_string(text: &str) -> String {
    let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_applescript_string_cannot_end_early() {
        assert_eq!(apple_string(r#"say "hi" \ bye"#), r#""say \"hi\" \\ bye""#);
    }
}
