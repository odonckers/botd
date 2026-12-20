---
title: Brand
description: The botd mark, a screen whose eyes are a block cursor and an underline cursor, with its type, its colors and the rules for using them.
---

botd looks modern and plain: black, white and grays, the terminal's ANSI colors for meaning, and a bot that winks. Front ends built on the botd protocols are welcome to use the mark to show that they speak to botd.

## The mark

The mark is a screen with two eyes. Both eyes are terminal cursors: the left is a block cursor and the right an underline cursor, so the bot winks. It reads as a face at 16 pixels and as a cursor in a line of text. On the site the bot blinks every few seconds, and the winking eye opens when you point at it.

| File | Use |
| --- | --- |
| [`mark-dark.svg`](https://github.com/odonckers/botd/blob/main/docs/brand/mark-dark.svg) | The mark in white, for dark backgrounds. |
| [`mark-light.svg`](https://github.com/odonckers/botd/blob/main/docs/brand/mark-light.svg) | The mark in black, for light backgrounds. |
| [`mark.svg`](https://github.com/odonckers/botd/blob/main/docs/brand/mark.svg) | Follows the reader's light or dark setting. The site's favicon. |
| [`lockup-dark.svg`](https://github.com/odonckers/botd/blob/main/docs/brand/lockup-dark.svg), [`lockup-light.svg`](https://github.com/odonckers/botd/blob/main/docs/brand/lockup-light.svg) | The mark beside the name. |
| [`icon.svg`](https://github.com/odonckers/botd/blob/main/docs/brand/icon.svg), [`icon-512.png`](https://github.com/odonckers/botd/blob/main/docs/brand/icon-512.png) | The mark on a square black tile, for avatars and app stores. |

Keep the mark black or white, never in a color. Leave space around it at least as wide as one eye. Do not redraw the eyes, round the cursor corners, or add a mouth.

## The name

The name is always lowercase: botd, bot, botd-mem. In the lockup it is set in JetBrains Mono ExtraBold and drawn as outlines, so the files need no font.

## Type

The site uses Blume's default faces: Inter for text, and JetBrains Mono for code, the same face as the logo. Both are released under the SIL Open Font License, and the site serves them itself.

## Color

The base is black, white and grays. The ANSI colors carry meaning, as they do in a terminal: links and notes are blue, tips green, cautions yellow and danger red, and code is colored by kind. Each color has a bright value for dark pages and a deep one for light pages. Every color and text gray clears a 4.5:1 contrast ratio against its background.

| Name | Dark pages | Light pages |
| --- | --- | --- |
| Ink and paper | `#0a0a0a` | `#ffffff` |
| Red | `#ff5f5f` | `#c41a16` |
| Green | `#5fd75f` | `#157030` |
| Yellow | `#ffd75f` | `#8a5a00` |
| Blue | `#5fafff` | `#0b5cad` |
| Magenta | `#d787ff` | `#8b2fb0` |
| Cyan | `#5fd7d7` | `#0b6e78` |

The mark stays black or white. The current page and the primary button swap ink and paper. Corners are softly rounded, and notes are tinted panels with a hairline border.

The `botui` TUI has no colors of its own. It draws with the terminal's palette, so it takes the colors of whatever theme the terminal uses.
