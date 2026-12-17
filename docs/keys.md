---
title: Keys and the look of the TUI
description: How the TUI's keys are layered, how to move between panes with ^x, the vim keys in the composer, and how to set borders and color.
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
| `p` or space    | Open the picker to switch or start a session.       |
| `t`             | Show or hide the task pane.                         |
| `?`             | Show every key.                                     |
| `q`             | Quit `bot`. The daemon and its sessions keep going. |
| esc, any other  | Leave the prefix and do nothing.                    |

The task pane is on the right and the composer is below the conversation, so `^x l` goes to the tasks, `^x h` comes back, `^x j` goes to the composer and `^x k` goes up to the conversation. At phone width, `^x l` opens the task pane over the conversation and `^x h` closes it.

Outside the composer, the conversation and task pane also take `p`, `t`, `?` and `q` without the prefix, and tab moves to the next pane.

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

## Borders and color

Set the border style in `config.toml`:

```toml
[tui]
border = "rounded"   # or "plain", "thick", "double", "none"
```

`none` draws no lines but keeps the same layout, so each pane's title stays on its top edge and the focused pane still shows in color. The setting is read when `bot` starts.

The TUI draws only with your terminal's sixteen named colors and its own foreground and background, so it follows your terminal's theme, light or dark. It never sets a color of its own. To turn color off and keep only bold, dim and reverse, set `NO_COLOR` to any value, as [no-color.org](https://no-color.org) describes.

> **Not yet available:** rebinding these keys in `[keys]`, which the [configuration reference](./configuration.md) describes. The TUI does not read `[keys]` yet.
