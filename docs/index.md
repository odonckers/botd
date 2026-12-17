---
title: botd
description: A backing daemon for bots that anyone can attach to, defined by open protocols.
template: splash
hero:
  tagline: A backing daemon for bots that anyone can attach to. It runs your coding agents, and its open protocols let any front end, agent or harness speak to it.
  image:
    html: '<svg class="botd-face" viewBox="0 0 32 32" role="img" aria-label="The botd mark, a screen whose eyes are a block cursor and an underline cursor"><path class="tile" d="M8 4h16a6 6 0 0 1 6 6v12a6 6 0 0 1-6 6H8a6 6 0 0 1-6-6V10a6 6 0 0 1 6-6z"/><rect class="eye block" x="8" y="9" width="6" height="9"/><rect class="eye under" x="18" y="14" width="6" height="4"/></svg>'
  actions:
    - text: Install
      link: /install/
      icon: right-arrow
    - text: Read the wire protocol
      link: /protocol/
      variant: minimal
---

botd runs in the background on your machine and drives the coding agents you already have, starting with Claude Code. It keeps **bots**, named agents with a memory of their own, that take **tasks** and start as many threads as a task needs. It also runs plain **sessions** for ordinary work.

`bot` attaches from any terminal, on that machine or another. Or write your own front end: the protocols between the daemon, its front ends and its agents are published here as specifications.

> **Status: early.** The daemon runs Claude Code sessions, which you start and work in from the TUI or with `bot new`. Bots and tasks come next. See the [roadmap](https://github.com/odonckers/botd/blob/main/ROADMAP.md).
