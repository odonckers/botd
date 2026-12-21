---
title: Brand
description: Where to use the Relay cursor mark and the lowercase botd name on the site, in the README and at favicon size.
---

The Relay cursor mark identifies the botd daemon. Front ends that speak the botd protocols may use it to identify the service they connect to. Keep each client’s own name visible.

## The mark

Use black (`#000000`) on light backgrounds and white (`#ffffff`) on dark backgrounds. Switch the ink with the page theme. The rounded square has a small notch in its lower edge. Keep the tall block and short wink on the same baseline. The mark stays still, including on page load and hover. Use the small drawing at 16 logical pixels even on high-density displays. At 24 pixels and above use the 32-unit drawing, scaled proportionally.

| Placement | Artwork |
| --- | --- |
| Browser tab | [Small SVG](./site/public/favicon.svg) for both themes and [ICO](./site/public/favicon.ico) for older light tabs |
| Site header | [Horizontal lockup](./site/public/logo.svg) at 32 CSS pixels high, linking home |
| Homepage | [Adaptive mark](./docs/brand/mark.svg) above the heading, using the page theme for ink |
| README | [Black lockup](./docs/brand/lockup-light.svg) or [white lockup](./docs/brand/lockup-dark.svg) at 64 pixels high |
| Standalone | [Black mark](./docs/brand/mark-light.svg) or [white mark](./docs/brand/mark-dark.svg) |
| Repository avatar only | [Square tile](./docs/brand/icon.svg) or [512 px PNG](./docs/brand/icon-512.png) |
| Shared links | [1200 × 630 card](./site/public/social-card.png) |

## The name

Write **botd** in lowercase. Keep the name readable beside the mark. Give a standalone image the accessible name `botd`. Hide decorative duplicates from screen readers when the same name is already in the heading or link.

## Type

The site serves Inter for text and JetBrains Mono for code. Both use the SIL Open Font License.

## Color

Keep the symbol and wordmark monochrome. The following colors belong to the interface. They distinguish links, focus, code and notices. Keep text labels for decisions and errors.

| Name | Dark pages | Light pages |
| --- | --- | --- |
| Ink and paper | `#0a0a0a` | `#ffffff` |
| Red | `#ff5f5f` | `#c41a16` |
| Green | `#5fd75f` | `#157030` |
| Yellow | `#ffd75f` | `#8a5a00` |
| Blue | `#5fafff` | `#0b5cad` |
| Magenta | `#d787ff` | `#8b2fb0` |
| Cyan | `#5fd7d7` | `#0b6e78` |

The terminal client uses the user’s palette. Keep the plain text name and status labels available without graphics or color.
