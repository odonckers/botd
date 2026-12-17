---
title: Brand
description: The botd mark, its type and its colors, and how to use them.
---

botd looks like an old terminal: black, white and grays, set in a monospace face. Front ends built on the botd protocols are welcome to use the mark to show that they speak to botd.

## The mark

The mark is a screen with two eyes. Both eyes are terminal cursors: the left is a block cursor and the right an underline cursor, so the bot winks. It reads as a face at 16 pixels and as a cursor in a line of text.

| File | Use |
| --- | --- |
| [`mark-dark.svg`](https://github.com/odonckers/botd/blob/main/docs/brand/mark-dark.svg) | The mark in white, for dark backgrounds. |
| [`mark-light.svg`](https://github.com/odonckers/botd/blob/main/docs/brand/mark-light.svg) | The mark in black, for light backgrounds. |
| [`mark.svg`](https://github.com/odonckers/botd/blob/main/docs/brand/mark.svg) | Follows the reader's light or dark setting. The site's favicon. |
| [`lockup-dark.svg`](https://github.com/odonckers/botd/blob/main/docs/brand/lockup-dark.svg), [`lockup-light.svg`](https://github.com/odonckers/botd/blob/main/docs/brand/lockup-light.svg) | The mark beside the name. |
| [`icon.svg`](https://github.com/odonckers/botd/blob/main/docs/brand/icon.svg), [`icon-512.png`](https://github.com/odonckers/botd/blob/main/docs/brand/icon-512.png) | The mark on a square black tile, for avatars and app stores. |

Keep the mark black or white, never in a color. Leave space around it at least as wide as one eye. Do not redraw the eyes, round the cursor corners, or add a mouth.

## The name

The name is always lowercase: botd, bot, botmemd. In the lockup it is set in IBM Plex Mono SemiBold and drawn as outlines, so the files need no font.

## Type

| Face | Sets |
| --- | --- |
| IBM Plex Mono | The name, headings, navigation, buttons and code. |
| IBM Plex Sans | Reading text. |

Both faces are released under the SIL Open Font License. The site serves them itself and asks no font host for anything.

## Color

There is no hue. The site uses one gray ramp for dark and light pages, and every text step clears a 4.5:1 contrast ratio against its background.

| Name | Value |
| --- | --- |
| Ink | `#0a0a0a` |
| Paper | `#f5f5f5` |
| Grays | `#1c1c1c`, `#262626`, `#383838`, `#5c5c5c`, `#8f8f8f`, `#a3a3a3`, `#c4c4c4`, `#ececec` |

The one accent is reverse video: the current page, the primary button and selected text swap ink and paper, as a terminal shows a selection. Blocks have square corners, like a cursor.

The `bot` TUI has no colors of its own. It draws with the terminal's palette, so it takes the colors of whatever theme the terminal uses.
