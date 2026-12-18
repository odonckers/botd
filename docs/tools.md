---
title: Tools that work well with botd
description: The terminal tools we suggest beside botd, for diffs, Git, Markdown and files, and how botd hands work to them.
---

botd lives in your terminal next to the tools you already use. It does not draw its own diff viewer, Git client or Markdown reader. Good ones exist, and you have probably picked yours. Instead, `bot` opens the tool you name, in the right directory, for the thread you are looking at.

> **Partly built.** The suggestions below work today on their own. The `[tools]` settings that open them from `bot` come in milestone 4. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) has the rest.

## How botd uses them

Each kind of tool has one setting in `config.toml`. Under [Rex](https://www.superlogical.com/rex), `bot` opens the tool in a split to the right of the current block, so the conversation stays in view. In any other terminal, `bot` hands the screen to the tool and comes back when it exits, as `git commit` does with your editor.

```toml
[tools]
diff     = "ydiff -s"
git      = "lazygit"
markdown = "leaf --watch {file}"
files    = "yazi"
browser  = "carbonyl {url}"
```

The command runs in the directory of the thread on screen, its worktree when it has one. `{file}` is the file you picked, `{url}` the link you picked, and `{base}` the commit the thread started from. When a setting is unset, the action that uses it is hidden.

## Diffs

| Tool | Why |
| --- | --- |
| [ydiff](https://github.com/ymattw/ydiff) | Side-by-side, colored diffs of your workspace or of standard input, with a pager. Our default suggestion. |
| [delta](https://github.com/dandavison/delta) | A pager for `git diff` with syntax highlighting and side-by-side mode. Set it once in Git and every Git command uses it. |
| [difftastic](https://github.com/Wilfred/difftastic) | Compares the syntax tree, not the lines, so a moved block or a reformat reads as what it is. |

## Git

| Tool | Why |
| --- | --- |
| [lazygit](https://github.com/jesseduffield/lazygit) | Stage, commit, rebase and push from panels with single keys. |
| [gitui](https://github.com/gitui-org/gitui) | A fast Git TUI in Rust, close to lazygit in spirit. |
| [tig](https://jonas.github.io/tig/) | A quiet browser for history and blame. |

## Markdown

Bots write plans, notes and reports in Markdown, and a task links to each file its work touched, even after you move it. See [Files a task touched](https://github.com/odonckers/botd/blob/main/plans/files.md).

| Tool | Why |
| --- | --- |
| [leaf](https://github.com/RivoLink/leaf) | A Markdown previewer in the terminal that reloads on save with `--watch` and reads standard input. Our default suggestion. |
| [glow](https://github.com/charmbracelet/glow) | Renders Markdown in the terminal, with a file browser. |

## The web

Links in a conversation or on a task open in your terminal browser when you set `tools.browser`, and in your usual browser otherwise.

| Tool | Why |
| --- | --- |
| [Carbonyl](https://github.com/fathyb/carbonyl) | Chromium running in the terminal, so modern pages work. |
| [Browsh](https://www.brow.sh) | A text browser that renders pages with Firefox behind it. |
| [w3m](https://github.com/tats/w3m) | A quick, plain text browser for documentation and simple pages. |

Bots can browse too. [agent-browser](https://github.com/vercel-labs/agent-browser) is a command line a bot drives one command at a time, reading each page as compact text. Install it, or wrap it in a script, and bots can use it like any other tool.

## Files and editing

| Tool | Why |
| --- | --- |
| [yazi](https://github.com/sxyazi/yazi) | A fast file manager with previews. |
| [Helix](https://helix-editor.com) or [Neovim](https://neovim.io) | Modal editors. `bot` opens `$EDITOR` when you edit a message or a file. |

## Suggest a tool

A tool belongs on this page when it runs in any terminal, does one job well, and needs no account. Open a pull request that adds a row and says why.
