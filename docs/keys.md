---
title: Keys and the look of the TUI
description: How the TUI's keys are layered, how to move between panes with ^x, the task pane, the vim keys in the composer, and how to set borders, pane spacing and color.
---

The TUI keeps your hands on the keyboard and works the same in every terminal. Its keys come in layers. You only need three ideas to use all of them:

1. **The focused pane owns the keys.** The conversation, the composer and the task pane each have their own keys. The focused pane is drawn in your terminal's cyan, and its title is bold.
2. **^x moves between panes, from anywhere.** Press ^x, let go, then press a direction, as with tmux's prefix. It works while you type, so you never have to leave insert mode to switch panes.
3. **The composer is vim.** It starts in insert mode. Esc goes to normal mode, where motions, operators, text objects, visual mode, paste and undo work as in vim.

The options bar at the bottom always lists the keys of the layer you are in, and `^x ?` shows every key. You can tap anything in the bar.

## Moving between panes

Press ^x. The focused pane's title shows `^X PANES` in yellow, and the bar lists the pane keys. The next key does one thing and leaves the prefix:

| After ^x        | What it does                                        |
| --------------- | --------------------------------------------------- |
| `h` `j` `k` `l` | Focus the pane to the left, below, above or right.  |
| arrows          | The same as `h` `j` `k` `l`.                        |
| `w` or tab      | Focus the next pane.                                |
| `p` or space    | Switch to a session or bot, or start a session.     |
| `P` or `:`      | Open the command palette.                           |
| `t`             | Show or hide the task pane.                         |
| `?`             | Show every key.                                     |
| `q`             | Quit `bot`. The daemon and its sessions keep going. |
| esc, any other  | Leave the prefix and do nothing.                    |

The task pane is on the right and the composer is below the conversation, so `^x l` goes to the tasks, `^x h` comes back, `^x j` goes to the composer and `^x k` goes up to the conversation. At phone width, `^x l` opens the task pane over the conversation and `^x h` closes it.

Outside the composer, the conversation and task pane also take `p`, `P`, `t`, `?` and `q` without the prefix, and tab moves to the next pane.

## Switching and the command palette

Two lists float over the middle of the screen, as in VS Code:

- **`^x p` switches.** It lists the sessions and bots you can switch to, decisions waiting first, and starts a new session in any project or in a folder you type.
- **`^x P` runs a command.** It lists every command `bot` has, with its keys and what it does. Type to filter, then press enter to run one. Use it to find a command without learning its keys.

## The task pane

The pane on the right shows the decisions waiting on you, then a card for each task. A card's top edge shows the task's state and title: a turning spinner while it works, `!` when it waits on you, `○` when idle. Under it is what the task is doing now, such as the command it runs, and then the tree of threads working on it. A thread can start other threads, so the tree can go several levels deep.

On a bot, such as `chief`, the cards are the bot's tasks: open ones first, then the last five it finished. Each task's worker threads sit under the thread that started them, and its subtasks sit under it with their own workers. A plain session has no tasks, so it is its own one task, with the threads it started and the subagents its agent ran under it. A task's chat is its first worker thread, or the bot's own thread before it has one.

| In the task pane  | What it does                                            |
| ----------------- | ------------------------------------------------------- |
| `j` `k` `gg` `G`  | Select a decision or a task.                            |
| enter             | Open a decision's session, or the selected task's menu. |
| `d`               | Show the task's details: state, plan, changed files.    |
| `c`               | Open the task's chat with the composer ready.           |
| `l` `h`           | Show or fold away the task's thread tree.               |
| esc               | Go back to the conversation.                            |

The task menu lists Details, Chat and every thread in the tree. Pick one with `j` `k` and enter, or press `d` or `c`. A thread botd runs opens in the main pane; a subagent opens its details, with what it was asked and what it reported. Taps work too: tap a task to open its menu, or a thread to open it. When the pane has focus, its bottom edge shows which row you are on, as `1 of 3`.

The conversation shows the same tree where the agent reached other threads and tasks: `⑂ started 2 threads`, or `⑂ reached 3 threads and tasks` when it also filed subtasks or messaged threads. Each branch shows the call's state and what it reached, such as `started Read the login code`, `filed Release note` or `messaged Also check the logout page`, and a subagent shows the first line of what it reported.

The spinner is the only thing that moves on screen, and only while a task you can see is working.

## Writing in the composer

| In insert mode         | What it does                                       |
| ---------------------- | -------------------------------------------------- |
| enter                  | Send the message, or answer the open question.     |
| shift-enter            | Start a new line.                                  |
| alt-enter or ^j        | Start a new line, in every terminal.               |
| ^w                     | Delete the word before the cursor.                 |
| ^u                     | Delete to the start of the line.                   |
| esc                    | Go to normal mode.                                 |
| ^c                     | Interrupt the running turn.                        |

Shift-enter needs a terminal that reports it. Kitty, Ghostty, WezTerm, foot and Rex do, through the keyboard protocol they share, and `bot` turns it on when the terminal answers that it has it. Elsewhere, use alt-enter or ^j.

In normal mode, the composer takes vim's keys:

- **Motions**, with counts: `h` `j` `k` `l`, `w` `b` `e` and `W` `B` `E`, `0` `^` `$`, `gg` `G`, and `f` `t` `F` `T` with a character.
- **Operators** with a motion or a text object: `d` delete, `c` change, `y` copy. `dd`, `cc` and `yy` take whole lines.
- **Text objects** after an operator or in visual mode: `iw` `aw`, `iW` `aW`, `ip` `ap`, quotes with `i"` `a"`, `i'` and ``i` ``, and brackets with `i(` or `ib`, `i[`, `i{` or `iB`, and `i<`.
- **Shorthands**: `x` `X`, `D` `C`, `s` `S`, `Y`, `r` with a character, `J` to join lines, and `~` to switch case.
- **Insert**: `i` `a` `I` `A`, and `o` `O` to open a line below or above.
- **Paste and undo**: `p` `P` put back what was deleted or copied, `u` undoes and ^r redoes. Everything typed in one stay in insert mode is one change.
- **Visual mode**: `v` selects characters and `V` whole lines. Move to grow the selection, `o` jumps to its other end, then `d`, `c`, `y`, `p`, `J` or `~` act on it.
- **Enter** sends, and **esc** drops a count or a half-typed command. Esc does not leave the composer: `^x k` does.

The composer's title shows the mode: `INSERT` in green, `NORMAL` in blue, `VISUAL` in magenta. Keys typed toward a command, such as `2d`, show on the right of its title until the command is done.

> **Not yet available:** `.` to repeat, search with `/`, marks, macros and named registers. Copy and paste stay inside `bot`; the system clipboard is not used yet.

## Borders, spacing and color

Set the border style and how the panes sit together in `config.toml`:

```toml
[tui]
border = "rounded"   # or "plain", "thick", "double", "none"
panes = "boxed"      # or "relaxed", "compact"
```

- `boxed` draws a box around each pane.
- `relaxed` draws the same boxes with a space around each one. Below 80 columns it falls back to `boxed`.
- `compact` draws no boxes, only one line between panes, with each title on the line above its pane.

`border = "none"` draws no lines but keeps the same layout, so each pane's title stays on its top edge and the focused pane still shows in color. Both settings are read when `bot` starts.

The options bar shows each key in bold cyan and what it does in your terminal's text color, with no background, as lazygit does.

The TUI draws only with your terminal's sixteen named colors and its own foreground and background, so it follows your terminal's theme, light or dark. It never sets a color of its own. To turn color off and keep only bold, dim and reverse, set `NO_COLOR` to any value, as [no-color.org](https://no-color.org) describes.

> **Not yet available:** rebinding these keys in `[keys]`, which the [configuration reference](./configuration.md) describes. The TUI does not read `[keys]` yet.
