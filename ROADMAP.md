# Roadmap

## Status

Use the [installation check](https://botd.sh/install#start) to identify the commands on a machine. For a change that spans components, start with the [repository map](./README.md#repositories).

<a id="the-shape"></a>
<a id="three-promises"></a>
<a id="chief-from-the-first-start"></a>
<a id="how-you-work-with-it"></a>
<a id="quick-questions"></a>
<a id="tasks"></a>
<a id="memory"></a>
<a id="the-activity-log"></a>
<a id="bots-can-do-what-botd-does"></a>
<a id="bots-working-together"></a>
<a id="approval-gates-and-asks-that-find-you"></a>
<a id="done-the-foundation"></a>
<a id="1-a-first-build-you-can-try"></a>
<a id="2-memory"></a>
<a id="done-3-bots-and-tasks"></a>
<a id="done-4-living-in-the-terminal"></a>
<a id="9-first-release"></a>

### What works today

- **Bundled release.** The daemon, client and memory server install together. [Compare the executables](./docs/upgrading.md#what-changed) before using examples from the source tree.
- **Source build.** The combined CLI manages [bots, sessions and tasks](./docs/concepts.md). The terminal client and memory server install separately. See [commands](https://botd.sh/commands) and [configuration](https://botd.sh/configuration).
- **Task coordination.** Bots can order work, delegate within their access rules and request decisions. The [task order design](./plans/task-order.md) covers failure and cancellation.

<a id="blood-migration"></a>

### Source previews

[Pulse](https://botd.sh/clients#try-pulse) and the [botlib packages](https://botd.sh/libraries) let you try a terminal interface or build a client. [Heme](./docs/heme.md) is experimental. Choose a [configured harness](./docs/harnesses.md) to run a model.

Use synthetic data for [offline replay](./blood/replay/README.md), [store recovery](./blood/store-recovery/README.md) and [memory integration](./blood/memory/README.md). Keep existing services and original data available until recovery and rollback have been verified.

### Specifications

Use the [protocol index](https://botd.sh/protocols) to find Wire, the agent tool endpoint, Priming and the memory API. Heme maintains the [conversation file format](https://github.com/odonckers/heme/blob/main/docs/conversation.md). The [architecture specification](./.ael/) describes internal boundaries.

<a id="milestones"></a>
<a id="8-breadth"></a>

### Planned

These designs describe goals. Check the references above before relying on a proposed command or setting.

<a id="5-artifacts-and-the-archive"></a>

#### Tasks and files

Keep [file links](./plans/files.md) attached to a task through moves and edits. Make completed work searchable after archiving and show the state of linked reviews.

<a id="6-routines-webhooks-and-scripts"></a>

#### Routines, webhooks and scripts

Run approved scripts on schedules or events. Keep webhook listeners off by default and authenticate each hook. Record each run on the task so the owner can investigate a failure.

<a id="10-many-daemons-and-shared-bots"></a>

#### Many daemons, shared bots

[Remote access](./docs/server.md) lets a client connect to another machine. The [daemon linking proposal](./plans/machines.md) adds checks on both sides of a handoff. [Shared chats](./plans/chats.md) need per-person access and attribution, including who can answer a decision. The [household example](./docs/household.md) shows why those boundaries matter.

<a id="11-a-desktop-for-bots"></a>

#### A desktop for bots

Give a bot an isolated Linux desktop for work that needs a screen. Let the owner take control while input from the bot pauses. Keep task desktops disposable and record actions in the activity log.

<a id="12-skills-and-the-marketplace"></a>

#### Skills and the marketplace

The [skills proposal](./plans/skills.md) covers reusable instructions and approval for scripts. The [marketplace proposal](./plans/marketplace.md) covers package review, access requests and updates.

<a id="harnesses"></a>
<a id="7-open-protocol-specifications"></a>
<a id="13-mistral-acp-agents-pi-and-model-apis"></a>

#### Clients and harnesses

Check independent implementations against shared protocol cases. Compare the [SDK design](./plans/sdks.md) with the [available packages](https://botd.sh/libraries). Keep [in-app model conversations](./plans/bitloop.md) separate from daemon-managed work and verify how each harness handles permissions, resuming work and cancellation.
