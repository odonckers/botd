---
title: Marketplace
description: Install a bot, a whole team of bots, or a skill from a marketplace, a Git repository where every package is vetted in a pull request.
---

> **Planned for milestone 12.** This page describes the marketplace as it will work. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) says what works today.

A marketplace is a Git repository of packages. A package is a bot, a team of bots, or a skill, with everything it needs: bot files, souls, skills, scripts, routines and profiles. You can install one bot that writes release notes, or a team of forty bots with their reporting tree, their scripts and their skills, and have it working in your botd in one step.

The official marketplace is [odonckers/botd-marketplace](https://github.com/odonckers/botd-marketplace). Anyone can run another: a marketplace is only a repository in the format on this page, so a team can keep a private one for its own bots.

## What a package holds

```text
botd-marketplace/
  marketplace.toml
  packages/
    newsroom/
      package.toml
      README.md
      bots/
        editor.toml
        editor.soul.md
        reporter.toml
        fact-checker.toml
        ...
      skills/
        house-style/SKILL.md
        fact-check/
          SKILL.md
          scripts/sources.sh
      scripts/
        wire-feed.sh
      routines/
        morning-desk.toml
      profiles/
        copy-editor.toml
```

Every folder but `bots/` is optional, and each holds files in the same format as the folder of the same name in `$XDG_CONFIG_HOME/botd/`. There is no package-only format for a bot or a skill: what you install is what you would have written by hand.

- A **bot package** holds one bot.
- A **team package** holds several bots and the tree they form, with one `top` bot that the rest report to, directly or through others.
- A **skill package** holds skills and no bots.

### package.toml

```toml
name = "newsroom"
version = "1.2.0"
description = "An editor, four reporters and a fact-checker who turn a brief into a checked article."
license = "MIT"
owners = ["odonckers"]
top = "editor"
```

| Key           | Type             | Meaning |
| ------------- | ---------------- | ------- |
| `name`        | string           | The package's name, the same as its folder: lowercase letters, digits and `-`. |
| `version`     | string           | A semantic version. Raise it with every change. |
| `description` | string           | One or two sentences, shown in `bot packages search` and before you install. |
| `license`     | string           | An SPDX license expression. |
| `owners`      | array of strings | GitHub logins who review changes to this package. |
| `top`         | string           | In a team package, the bot the others report to. Required when `bots/` holds more than one bot. |
| `botd`        | string           | The botd versions the package works with, such as `">=0.3"`. Default: any. |

A package does not declare the access it needs. botd reads that from the bot files themselves, so the summary you approve can never disagree with what the files say.

### marketplace.toml

```toml
name = "botd"
description = "The official botd marketplace."
```

The list of packages is not kept by hand. botd reads `packages/*/package.toml`, so a package is listed the moment its pull request merges.

## The rules every package keeps

`bot packages check <folder>` checks a package against these rules. The marketplace's CI runs it on every pull request, and botd runs it again on your machine before it shows you anything to install, so a marketplace that skipped its CI still cannot hand you a package that breaks them.

1. **Every file is valid.** Bot files, profiles and routines pass the same schema checks as your own files. Every skill has a `SKILL.md` whose `name` matches its folder. Every script has a script header.
2. **Text only.** No binaries, no archives, nothing over 1 MB, and no more than 2,000 files. Scripts are source you can read.
3. **No model and no account.** Bot files and profiles name no `model`, `model_options` or provider. Installed bots run on your `threads.default_model`, with your sign-in.
4. **Nothing looser than your defaults.** No `permission_mode` looser than `threads.permission_mode`'s default. No webhook routine turned on. No `[notify]`, `[memory]`, `[store]` or other `config.toml` settings.
5. **The package reaches only itself.** `reports_to`, `talk_to`, `delegate_to` and `configure` name only bots in the same package, `self`, and the groups `manager`, `reports`, `team` and `peers`. Never `all`, `routines`, `scripts` or `settings`, and never a bot outside the package. `create_bots` may be `no` or `ask`, never `yes`. A team's tree has no loops, and its `top` bot reports to nobody in the package.
6. **No memory and no secrets.** A package carries no memories, no activity log and no keys. A secret scanner runs over every file.
7. **Names are free.** Bots, skills, scripts, routines and profiles are named so they do not clash with another package in the same marketplace.

What the rules cannot check, a person does.

## Vetting, in a pull request

Every package, and every change to one, lands in the marketplace by pull request. Nothing is pushed straight to `main`.

- **CI checks the rules.** `bot packages check` runs on every package the pull request touches, and posts the access summary that `bot install` would show, so the reviewer sees what a user will be asked to approve.
- **A person reads it.** The repository's rules require an approving review from a maintainer, and from an owner of the package when it already exists. A change to a script, a skill's scripts or a bot's `[access]` table is called out in the summary, since those are what run as the user.
- **Merges are the release.** The marketplace has no publish step. Once a pull request merges, `bot packages fetch` sees it.

## Installing

```sh
bot packages search writing
bot install newsroom
```

1. **botd fetches the marketplace.** `bot packages fetch` fetches each marketplace you configured into `$XDG_CACHE_HOME/botd/marketplaces/<name>/` with Git, and `bot install` fetches first when the copy is older than a day. That fetch is the only thing the marketplace does over the network. There are no accounts, no install counts and no telemetry.
2. **botd checks the package.** It runs the rules above on the package as it is at the fetched commit.
3. **You see all of it.** One decision waits in your queue: the bots, the tree they form and where it joins yours, the access each bot asks for, every skill, and every script in full, routines and their triggers, and anything that can leave the machine. `bot install --show` prints the same without installing.
4. **On your yes, botd writes the files.** Bots go to `bots/`, skills to `skills/`, scripts to `scripts/`, and so on, as ordinary files you can read and edit. The scripts the package brings count as approved by that yes, and botd records the hash of each one, as it does for any approved script.
5. **botd records where they came from.** `$XDG_CONFIG_HOME/botd/installed.toml` lists each installed package with its marketplace, commit, version and the hash of every file it wrote. The install is an event in the activity log.

Installing a team of forty bots starts nothing. A bot is a file until it gets work, so an installed team costs nothing until you or a routine hand it a task.

### Where a team joins your tree

The package's `top` bot reports to you unless you say otherwise. `--under <bot>` puts it under one of your bots instead, such as `bot install newsroom --under chief`. That bot's own file is not changed, but its `delegate_to` takes `reports` by default, so it can hand the team work at once. The install decision says so.

### When names clash

If a bot, skill, script, routine or profile in the package has the name of one you already have, `bot install` stops and names them. `--as <prefix>` installs every name in the package as `<prefix>-<name>` and rewrites the references between the package's own files to match, so `bot install newsroom --as news` gives you `news-editor` and `news-reporter`.

## Updating and removing

- **`bot packages update [<package>]`** fetches, then shows what changed since the installed commit as one decision with the whole diff. A file you edited since you installed it is left as you made it, and the decision shows both versions so you can take the new one by hand. A change that widens access, adds a script or changes one waits for your yes like a new install.
- **`bot uninstall <package>`** removes the files the package wrote that you have not changed, and lists the ones you have, which it leaves. It never touches a bot's memory or its activity log. Use `bot memory` to forget what those bots learned, if you want it gone too.
- **`bot packages list`** lists your packages, their versions, and whether a marketplace has a newer one.

## Making a package

- **`bot packages new <name>`** makes a folder with a `package.toml` and empty folders.
- **`bot packages export <bot>... --to <folder>`** makes a package from bots you already have: their files, souls, the skills and scripts they use, and the tree between them. It leaves out models, memories and anything the rules forbid, and tells you what it left out.
- **`bot packages check <folder>`** runs the rules and prints the access summary.

Then open a pull request on the marketplace that adds the folder under `packages/`.

## Marketplace settings

```toml
# ~/.config/botd/config.toml
[marketplaces]
botd = "https://github.com/odonckers/botd-marketplace"
work = "git@github.com:acme/bots.git"
```

| Key                   | Type   | Default                                                       | Meaning |
| --------------------- | ------ | ------------------------------------------------------------- | ------- |
| `marketplaces.<name>` | string | `botd = "https://github.com/odonckers/botd-marketplace"`       | The Git URL of a marketplace. Set `botd = ""` to drop the official one. Nothing is fetched until you run `bot packages search`, `bot install` or `bot packages fetch`. |

`bot install <marketplace>/<package>` picks a marketplace when two have a package of the same name.

## Open like the rest

The package and marketplace format is part of botd's published specifications, so another daemon or tool can read a botd marketplace and install its packages. Bots in a package use the same files as bots you write, and their skills are [Agent Skills](./skills.md), so a skill from a marketplace works in Claude Code and Codex on their own too.
