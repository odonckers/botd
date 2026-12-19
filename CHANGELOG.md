# Changelog

Every release of botd, from its commits.

## 0.2.0 (2026-12-19)

### Features

- **tui:** terminal colors, bordered panes, a ^x pane prefix and vim in the composer (#41)
- **tui:** task cards with thread trees, a command palette, and relaxed and compact panes (#42)
- **store:** **Breaking:** keep the event store in postgresql, run by botd by default (#43)
- **cli:** bot attach --session and --thread open one session in the tui (#47)
- **claude:** say plainly when a turn fails for billing, an account hold or a usage limit (#49)
- **install:** add a curl-to-sh installer at botd.sh/install.sh (#48)
- **config:** refuse a claude plan token in provider env, and document using a plan (#51)
- run claude code without an untrusted project's own settings, hooks and mcp servers (#52)
- **store:** record every step botd takes in an activity log (#45)
- bot log reads the activity log, scoped per bot by postgresql roles (#58)
- **cli:** bot sessions --grep lists the sessions where a text was said (#60)
- bots with a default chief, souls and priming on every turn (#63)
- tasks, bot run and an agent tool endpoint for workers (#64)
- **tui:** show a bot's real tasks, workers and subtasks in the task pane (#65)
- captures and durable decisions that wait for you (#67)
- **provider:** drive mistral vibe and other acp agents, and plan pi and an api driver (#61)
- **tui:** show agent questions and attention items in the decision queue (#75)
- **provider:** run botd's own agent loop against mistral and openai-compatible apis (#72)
- **cli:** bot backup, bot restore and the database in botd status (#68)
- bot access rules, hand-offs and approval gates (#78)
- **provider:** drive pi through its rpc mode (#77)
- every event and step names who wrote it, how, and for whom (#79)
- let bots configure botd through bot, within their access (#82)
- **client:** reach a daemon on another machine through a bridge route (#84)
- **memory:** add botd-memory-server and build botmemd on it (#85)
- **cli:** add bot memory check to test a memory server (#86)
- **engine:** cap each provider instance's running sessions (#57)
- let bots open and list plain sessions, hold steps from presets (#87)
- **tui:** open [tools] commands for the thread on screen (#90)
- pick a thread's profile and model by its project's folder (#89)
- **tui:** name the rex tab, report status and resume, open tools in splits (#91)
- let bots read, message and stop plain sessions, and add bot paths (#92)
- route notifications to the front end in use, else to notifiers (#94)
- run botd with docker compose on a nas (#97)
- put your own inference first, and frame botd around a household's bots (#98)
- **tui:** report focus to the server and show its notifications (#99)
- get a fresh install to daily use: botmemd autostart, service restart, postgresql (#96)
- **tui:** open a link from the thread in a terminal browser (#103)

### Fixes

- **provider:** say how to sign in when an instance is not signed in (#55)

### Docs

- **spec:** move priming into botd, drop mordant, and add bot souls (#39)
- add workflows, a layers page and mermaid diagrams (#44)
- **roadmap:** plan a linux desktop in a container for bots (#50)
- frame botd as agents run as a service of the operating system (#54)
- **roadmap:** plan skills on bots and a botd marketplace (#53)
- **files:** link task files in place so they survive moves (#59)
- restructure botd.sh by kind of page, with one status page and one concepts page (#71)
- replace the guides with one commands page, and ways to work with one page (#73)
- name sections and pages by one pattern (#76)
- plan client and memory server packages in four languages (#83)
- **spec:** set project-scoped keys by folder with [[folders]] (#88)
- plan bitloop, botd's agent loop as a library with swift bindings (#95)
- set the docker example's model on its provider (#102)
- list daemon notifications as built in the roadmap (#101)

### refactor

- **Breaking:** rename providers to harnesses, profiles and providers (#81)
- **Breaking:** split bitloop out of the botd harness and rename it (#100)

## 0.1.0 (2026-12-17)

### Features

- botd, an always-on daemon for agents, with the bot client
- **docs:** a winking cursor mark, ansi colors and a modern look for botd.sh (#28)
- botmemd and the memory protocol (milestone 2) (#15)
- **docs:** build botd.sh with blume, grouped by what readers come to do (#30)
- bot ask and bot sessions (#37)

### Fixes

- **docs:** send home page links to pages, not raw markdown, and gate on blume audit (#33)

### Docs

- plan the tab workflow and task system, and suggest tools (#9)
- plan botmemd, a memory daemon beside botd (#10)
- **spec:** tasks as a tree with artifacts, archive and search; tabs and tools (#11)
- plan routines, webhooks and script tools, and suggest terminal browsers (#12)
- **spec:** botmemd, a memory daemon beside botd, and the memory protocol (#13)
- **spec:** routines, webhooks and script tools (#14)
- **spec:** bots working together, approval gates and daemon notifications (#16)
- **spec:** **Breaking:** one postgresql database with the activity log, and bots using bot (#17)
- **spec:** provider accounts keep their terms, and untrusted projects load no agent config (#26)
- **spec:** chief, a default bot from the first start (#27)
- plan many daemons, addresses and shared bots (#31)
- **spec:** addresses, message origins, daemon links and shared bots (#34)
- **spec:** bot ask for quick questions, and resuming any session (#35)

