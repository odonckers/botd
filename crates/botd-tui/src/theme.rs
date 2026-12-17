//! The styles the TUI draws with, by what they mean. Every color is one of
//! the terminal's sixteen named colors, so the user's terminal theme
//! decides how each looks, light or dark.

use botd_config::value::{Border, Panes};
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;

/// How the panes look, from `[tui]` and the environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub border: Border,
    pub panes: Panes,
    /// Colors are drawn. Off when `NO_COLOR` is set: text attributes stay.
    pub color: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            border: Border::Rounded,
            panes: Panes::Boxed,
            color: true,
        }
    }
}

impl Look {
    /// `border` and `panes` from the configuration, with color unless
    /// `NO_COLOR` is set to anything but the empty string, as no-color.org
    /// asks.
    pub fn from_env(border: Border, panes: Panes) -> Self {
        Self {
            border,
            panes,
            color: std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
        }
    }

    /// The line set for pane borders. `none` draws spaces, so every style
    /// lays out the same and titles still sit on each pane's top edge.
    pub const fn border_set(self) -> border::Set<'static> {
        match self.border {
            Border::Rounded => border::ROUNDED,
            Border::Plain => border::PLAIN,
            Border::Thick => border::THICK,
            Border::Double => border::DOUBLE,
            Border::None => border::EMPTY,
        }
    }
}

/// Takes every color out of a drawn frame, keeping text attributes.
pub fn strip_colors(buffer: &mut Buffer) {
    for cell in &mut buffer.content {
        cell.fg = Color::Reset;
        cell.bg = Color::Reset;
    }
}

pub fn dim() -> Style {
    Style::new().add_modifier(Modifier::DIM)
}

pub fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

pub fn reversed() -> Style {
    Style::new().add_modifier(Modifier::REVERSED)
}

/// What has focus, and the marks that belong to botd.
pub const ACCENT: Color = Color::Cyan;

pub fn accent() -> Style {
    Style::new().fg(ACCENT)
}

/// The border of a pane without focus.
pub fn quiet_border() -> Style {
    Style::new().fg(Color::DarkGray)
}

pub fn focused_border() -> Style {
    Style::new().fg(ACCENT)
}

/// What the user wrote.
pub fn user() -> Style {
    Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
}

pub fn ok() -> Style {
    Style::new().fg(Color::Green)
}

pub fn working() -> Style {
    Style::new().fg(Color::Yellow)
}

pub fn error() -> Style {
    Style::new().fg(Color::Red)
}

/// Something that waits on the user.
pub fn attention() -> Style {
    Style::new().fg(Color::Magenta).add_modifier(Modifier::BOLD)
}

/// A tool, a command or a plan: what the agent does, not what it says.
pub fn tool() -> Style {
    Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD)
}

/// The row the keys act on in a focused list, as lazygit marks it: the
/// accent and bold, with no background.
pub fn chosen() -> Style {
    Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
}

/// Selected text, and the selected row of the picker.
pub fn selection() -> Style {
    Style::new()
        .fg(Color::Magenta)
        .add_modifier(Modifier::REVERSED)
}

/// The label of an editing mode or a key layer, as vim's status line shows
/// it, and the color that names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Badge {
    Insert,
    Normal,
    Visual,
    VisualLine,
    Pending,
    Pane,
}

impl Badge {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Insert => " INSERT ",
            Self::Normal => " NORMAL ",
            Self::Visual => " VISUAL ",
            Self::VisualLine => " V-LINE ",
            Self::Pending => " PENDING ",
            Self::Pane => " ^X PANES ",
        }
    }

    pub fn style(self) -> Style {
        let color = match self {
            Self::Insert => Color::Green,
            Self::Normal | Self::Pending => Color::Blue,
            Self::Visual | Self::VisualLine => Color::Magenta,
            Self::Pane => Color::Yellow,
        };
        Style::new()
            .fg(color)
            .add_modifier(Modifier::REVERSED | Modifier::BOLD)
    }
}
