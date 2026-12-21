---
title: Coding agent parity
description: Tasks and acceptance tests for using botd as a daily coding agent and matching the combined workflows of nine reference products.
---

# Coding agent parity

A developer should be able to open a dirty repository, approve a plan, let two workers edit independently, reconnect from another machine and keep only the changes they want. **Q01** tests that scenario. **Q03** decides whether a release covers the full comparison.

[Roadmap](../ROADMAP.md) · [Dot handoff](./coding-parity-dot.md) · [Progress](#progress)

## How to use the checklist

Start with **F01**. Read down the page and take the first open task whose dependencies are complete. The order below is one valid landing order. Independent tasks can branch from the same base. Tracks 1A, 1B and 1C can proceed together. A dependency means the prerequisite must be verified on the base you use. **Q03** waits for every other task, including additions. Keep IDs stable when moving work.

Each checkbox is one reviewable outcome. Each task gives the action to test after any audit notes. **Pass** gives the observable result. For a large task, add smaller checkboxes with suffixes such as P040a and P040b before coding. Each needs its own result, dependencies and evidence. Leave the parent open until the integrated behavior passes. Separate changes by repository and use published interfaces between them.

The December 20, 2026 audit covered 83 workflows in the local working trees, including uncommitted changes. Its 16 available, 33 partial and 34 missing ratings are historical. **Verify** protects an existing behavior, **Finish** closes a partial implementation and **Build** fills a gap. **Qualify** covers additional prerequisites and release tests. An open verification task does not mean the feature is missing. Do not count a declaration, adapter method, external CLI or manual workaround as proof of a native workflow.

The comparison uses positive examples. It makes no claim about products absent from a row. Keep hosted and delegated capabilities separate from native results. Do not average these workflows into a parity percentage.

| Reference | What to refresh |
| --- | --- |
| [Codex](https://developers.openai.com/codex/cli/reference/) | Terminal, worktrees, sandbox, [structured execution](https://developers.openai.com/codex/noninteractive/), [GitHub review](https://developers.openai.com/codex/integrations/github/) and cloud |
| [Claude Code](https://code.claude.com/docs/en/tools-reference) | Planning, [checkpoints](https://code.claude.com/docs/en/checkpointing), [extensions](https://code.claude.com/docs/en/features-overview), tools and team workflows |
| [Grok Build](https://docs.grok.com/build/modes-and-commands) | Goals, dashboard, workflows, session import and [CLI flags](https://docs.grok.com/build/cli/reference) |
| [Grok Bot](https://docs.grok.com/grok-bot/overview) | Persistent computers, handoffs, channels and [routines](https://docs.grok.com/grok-bot/skills-routines-and-automations) |
| [OpenCode](https://opencode.ai/docs/) | Commands, permissions, plugins and clients |
| [pi](https://github.com/earendil-works/pi/tree/main/packages/coding-agent) | Steering, conversation trees, export and extensions |
| [Gemini CLI](https://geminicli.com/docs/reference/commands/) | Context, rewind, planning and hooks |
| [Aider](https://aider.chat/docs/usage/commands.html) | Repository map, test feedback, Git and undo |
| [Copilot](https://docs.github.com/en/copilot/how-tos/copilot-cli) | GitHub, IDE, issue delegation and managed access |

## Where changes belong

Use these paths to start tracing each task. Check the current ownership rules before editing. For observable changes, update the [wire specification](../docs/specs/wire/index.md) or [agent tool specification](../docs/specs/agent-tools.md) first. Include relevant tests and behavior documentation with each change.

| Area | Starting paths and boundaries |
| --- | --- |
| CLI | `crates/botd/src/`, `crates/botd/tests/`, generated manuals and install docs |
| Wire | `crates/botd-protocol/`, `crates/botd-client/`, `crates/botd-server/` and protocol fixtures |
| Session | `crates/botd-domain/src/thread/`, `crates/botd-engine/`, Wire and the CLI or botui entry point |
| Policy | `crates/botd-config/`, `crates/botd-engine/` and adapter enforcement at each process boundary |
| VCS | `crates/botd-vcs/`, the engine checkpoint interface, server wiring and Wire |
| Loop | `crates/botd-harness-botd/` first. Only generic loop or workspace tool work belongs in botd-loop |
| Adapters | `crates/botd/src/serve.rs` and the matching `crates/botd-harness-*/` driver and tests |
| Extensions | `crates/botd-engine/src/skill.rs`, engine tools, config and the agent tool endpoint |
| Automation | `crates/botd-engine/`, `crates/botd-store/`, `crates/botd-server/` and CLI |
| TUI, Raycast | botd-tui or botd-raycast, each in its own repository under `src/` and its tests |
| Memory, SDK | botd-mem or botd-sdk through the documented protocols. See [client packages](./sdks.md) |
| Clients | Separate front ends using the published SDK. No web, mobile or Electron code in the daemon |

## Definition of done

Apply these checks to every ID. Use a short evidence entry under [Progress](#progress). Record the base revision, affected paths and acceptance evidence. Sizing is by track. M spans a few components, L covers a subsystem and XL requires coordination across systems or platforms.

- **Scope.** Verify the dependencies and identify the owning paths. Preserve existing user work. Use an isolated checkout for live tests.
- **Behavior.** Show the original failing case or the existing regression protection. Run automated success and refusal or recovery cases. A passing mock alone cannot prove a client workflow.
- **Live result.** Drive the stated scenario through the actual CLI, TUI, SDK or relevant client. Record the command, environment, observed result and any fixture or provider substitution.
- **Performance.** On the same fixture, measure the closest existing operation on the base before the change. Compare five matched runs per revision. Flag a median wall-time increase above 10% for investigation. For streaming use time to first output, for retained data use bytes, and for model calls record token usage. A new operation needs an agreed budget or a documented comparison before closure. Mark prose-only work as inapplicable with a reason.
- **Review.** Run repository checks and compare with the baseline. Record remaining limitations. Obtain operator review before merging an interaction change. Keep release verification separate from implementation.

## Progress

The checkboxes below are the task state. Append short dated records here for work in progress, blocked work, review, completion or reopening. Include ID, owner, base or change reference, checks and results, blocker if any, and the next exact action. Keep sensitive paths, credentials and raw transcripts out of committed evidence. Resume existing work before claiming another ID.

Initial state on 2026-12-20. All tasks await verification against the chosen base. Begin with F01.

The audit used a development checkout where the CLI and TUI reported 0.3.0 while [the latest listed daemon release](https://github.com/odonckers/botd/releases/tag/v0.2.0) was 0.2.0. The installed tools and development sources differed. Refresh both before using any result for a release decision.

## 0. Establish a reproducible baseline

M · Roadmap milestones 7, 9, 13. Start from a fresh checkout and record the versions a developer can actually install.

- [ ] **F01** Record a reproducible baseline · Qualify · CLI · Needs none
  - Record the commit, dirty paths, CLI versions, available profiles and published versions. Run the pinned architecture check and separate existing failures from new ones.
  - **Pass** · A second checkout can reproduce the inventory without a local launcher or private configuration. List unavailable routes explicitly.

- [ ] **F02** Make the profile ordering fixture portable · Build · CLI · Needs F01
  - Replace the hard-coded executable in the profile ordering test with a portable fixture.
  - **Pass** · Verify that both native and Claude profiles register in order on macOS and Linux. A missing executable still fails clearly.

- [ ] **F03** Make the memory editor fixture portable · Build · CLI · Needs F01
  - Replace the platform-specific in-place editor command in the test.
  - **Pass** · Edit and reopen a record on macOS and Linux. A failed edit leaves the old record unchanged.

- [ ] **F04** Normalize temporary project paths · Build · CLI, Raycast · Needs F01
  - Test the same project through its real path and a symlink in the CLI and Raycast fixtures.
  - **Pass** · Both paths resolve to the same project and preserve the session title. Run the tests with both macOS temporary roots.

- [ ] **F05** Report what a session can actually do · Build · Wire, CLI · Needs F01
  - Expose effective tools, policy, provider features and client commands after negotiation. Document the native, ACP, pi, Claude and Codex routes.
  - **Pass** · Compare the report with real commands for each available path. A failed probe or unsupported operation shows a reason. Distinguish internal driver methods from usable controls.

- [ ] **P072** Diagnostics and upgrades · Finish · CLI · Needs F05
  - At audit time · Status, paths, config checks and logs. Examples · Codex, Grok Build.
  - Unify release mismatch, adapter probe, credentials, database, socket and upgrade checks.
  - **Pass** · Simulate a missing database binary, a stale socket and an incompatible client. Each diagnostic identifies the remedy without printing credentials.

- [ ] **P032** Local or third-party model endpoints · Verify · Loop · Needs F05
  - At audit time · Mistral and OpenAI-compatible chat completions, including local servers. Examples · OpenCode, pi, Copilot.
  - Check streamed tools, cancellation and usage for each advertised backend.
  - **Pass** · Run a local endpoint without a key and a configured hosted fixture with one. Reject a partial tool call on a broken stream.

- [ ] **P036** Subscription sign-in and onboarding · Finish · CLI · Needs F05
  - At audit time · Existing CLI credentials or configured provider required. Examples · Codex, Claude Code, Grok Build, pi.
  - Offer supported sign-in, local model discovery, validation, logout and recovery.
  - **Pass** · Sign out and reopen a session. Require reauthentication without exposing tokens or forwarding a subscription login as an API key.

- [ ] **P024** Usage and context display · Finish · Loop, TUI · Needs F05
  - At audit time · Loop records usage events. No complete interactive budget display found. Examples · Codex, Grok Build.
  - Show model limit, tool consumption, totals and unknown pricing.
  - **Pass** · Compare the displayed usage with two recorded model replies. Reconnect without double counting. Report unavailable limits honestly.

- [ ] **P075** Remote control of a running session · Verify · Wire · Needs F05
  - At audit time · Bridge or paired TLS to a self-hosted daemon. Examples · Codex, Claude Code, Copilot.
  - Gate each release on pairing, revocation and reconnect.
  - **Pass** · Pair a device, reject code reuse, reconnect and revoke it. Existing and new connections stop. A bridge still works independently.

- [ ] **F06** Qualify a matched installation · Qualify · CLI, TUI, Memory · Needs F02, F03, F04, P072, P032, P036
  - Record the daemon, loop, memory and client versions together. Document the split from the older commands, migration, backup and recovery.
  - **Pass** · On a clean supported system, install a candidate, edit a fixture, restart, resume, upgrade and restore the backup. Confirm the same task and memory survive.

## 1A. Control execution

XL · Roadmap milestones 7, 8, 13. Enforce the same limits on the initiating agent, its workers and every tool process.

- [ ] **P037** Approval and denial before edits or shell · Verify · Policy · Needs F05
  - At audit time · Native approval-required mode includes a preview. Examples · Codex, Claude Code, Grok Build.
  - Check denied operations have no effects across clients.
  - **Pass** · Deny an edit and a command from a second client. Neither produces a file or starts the requested process.

- [ ] **P038** Granular allow and deny policies · Finish · Policy · Needs P037
  - At audit time · Tool categories, trust and ask-before rules exist. Examples · Claude Code, Grok Build, OpenCode, Copilot.
  - Scope decisions by operation, path, command, domain, project and duration.
  - **Pass** · A project denial overrides a broader allow. An expired approval prompts again and an unrelated project inherits nothing.

- [ ] **P040** OS-level shell and network isolation · Build · Policy, Loop · Needs P038
  - At audit time · Native guardrails do not confine approved subprocesses. Examples · Codex, Claude Code, Grok Build, Gemini CLI.
  - Enforce filesystem and egress limits on children and extensions. Report platform coverage.
  - **Pass** · Prove allowed writes succeed while an out-of-root write and an unapproved test network connection fail. An unavailable sandbox must block a session that requires isolation.

- [ ] **P043** Additional authorized directories · Finish · Policy · Needs P040
  - At audit time · Projects and working directories exist. Examples · Codex, Claude Code.
  - Grant explicit additional roots per session and revoke them on active workers.
  - **Pass** · Read a granted second root, revoke it and retry through an existing worker and a symlink. Both retries fail.

- [ ] **P041** Enforced plan before changes · Build · Policy, TUI · Needs P040
  - At audit time · Worker presets reject plan mode. Examples · Codex, Claude Code, Grok Build, Gemini CLI.
  - Restrict mutating tools and shell until approval, including delegated calls.
  - **Pass** · A plan may inspect files. Refusal leaves the checkout unchanged. Approval enables only the reviewed scope and a revised plan needs a fresh decision.

- [ ] **P039** Automatic risk review · Build · Policy · Needs P038
  - At audit time · Native mode list excludes classifier-based review. Examples · Codex, Grok Build.
  - Offer optional review with reasons and human fallback on uncertainty.
  - **Pass** · Replay allow, deny and uncertain decisions. A classifier cannot relax a hard denial and each outcome has an audit entry.

- [ ] **P042** Turn, time and spend ceilings · Finish · Policy · Needs P038, P024
  - At audit time · Loop step cap and shell timeout only cover parts. Examples · Claude Code, Grok Build.
  - Enforce shared budgets across workers, show remaining spend and stop predictably.
  - **Pass** · Two workers draw on one allowance. At exhaustion no additional call starts. Unknown prices cannot silently count as zero against a required spend cap.

## 1B. Own and recover edits

XL · Roadmap milestones 5, 8. Keep existing user edits intact through parallel work, review, restart and selective recovery.

- [ ] **P001** Read, page and search files · Verify · Loop · Needs F05
  - At audit time · Read, grep, glob and list with bounds and ignore rules. Examples · Codex, Claude Code, OpenCode, pi.
  - Test paging and ignored trees on a large repository.
  - **Pass** · Page across a match on a boundary without loss or duplication. Ignored files stay out of default search.

- [ ] **P002** Write files and replace exact spans · Verify · Loop · Needs P001, P037
  - At audit time · Unique matches and multi-edit per file. Examples · Codex, Claude Code, OpenCode, pi.
  - Keep ambiguous matches fail-closed and preview changes.
  - **Pass** · Two identical candidate spans produce a conflict with no writes. Accepting a unique replacement changes only that span.

- [ ] **P045** File checkpoints and undo · Build · VCS · Needs P002
  - At audit time · Server injects NoCheckpoints. Examples · Claude Code, Gemini CLI, Aider.
  - Restore only agent edits, preserve staged and untracked work, detect overlaps.
  - **Pass** · After restart, undo one turn in a dirty repository. Preserve user changes and surface a conflict when the user edited the same span. Disclose uncaptured shell changes.

- [ ] **P044** Managed worktrees per agent · Build · VCS · Needs P045
  - At audit time · Config fields exist. Preset path rejects worktree requests. Examples · Codex, Claude Code, Grok Build.
  - Create separate worktrees at a chosen ref and recover or clean them on restart.
  - **Pass** · Run two workers changing the same path. Each sees its own edit. Cleanup must retain an unmerged change until the owner decides.

- [ ] **P046** Review diffs and comment on hunks · Finish · VCS, TUI · Needs P045, P075
  - At audit time · External diff viewer and per-tool previews. Examples · Codex, Claude Code, Aider.
  - Render daemon diffs remotely, select hunks and feed comments back to the agent.
  - **Pass** · From a client with no checkout, accept one hunk and reject another. A stale diff cannot overwrite a newer edit.

- [ ] **P047** Commit, attribute and undo agent changes · Finish · VCS · Needs P046
  - At audit time · Possible by shell. Examples · Aider.
  - Separate existing user edits and offer opt-in commits with reversible ownership.
  - **Pass** · Commit only the selected agent hunks, inspect the commit, then undo it without disturbing a staged user change.

- [ ] **P048** Dedicated local code review · Build · VCS, CLI · Needs P046, P041
  - At audit time · A user can prompt for review. Examples · Codex, Claude Code.
  - Review branch, commit or dirty diff read-only and return ranked file and line findings.
  - **Pass** · Seed a known defect. Identify its path and line, leave HEAD and files unchanged and return an empty result for the clean control.

- [ ] **P003** Apply a multi-file patch · Build · Loop, VCS · Needs P045
  - At audit time · Can call Git or write files sequentially. Examples · OpenCode.
  - Validate every hunk first and report conflicts without half-applied files.
  - **Pass** · Apply a valid two-file change. A stale second hunk or cancellation before commit leaves both files unchanged.

## 1C. Expose conversation controls

L · Roadmap milestones 7, 8, 13. Drive existing adapter operations through public commands and truthful client controls.

- [ ] **P016** Resume and search previous work · Verify · Session · Needs F05
  - At audit time · Persisted sessions, grep and resume by ID. Examples · Codex, Claude Code, Grok Build, pi.
  - Resume after daemon restart and show retention limits.
  - **Pass** · Resume by ID after restart and search retained text across projects. A missing or ambiguous ID never starts a different session.

- [ ] **P017** Interrupt a running turn · Verify · Session · Needs F05
  - At audit time · Cancellation stops model stream and command group. Examples · Codex, Claude Code, pi, Aider.
  - Test cancellation during a write and a pending decision.
  - **Pass** · Interrupt a streaming command. Its children stop, a cancelled decision cannot authorize later work and the next turn succeeds.

- [ ] **P018** Queue follow-ups · Verify · Session · Needs P016
  - At audit time · Thread commands queue another message. Examples · Codex, Grok Build, pi.
  - Show delivery order and cancellation on reconnect.
  - **Pass** · Queue three messages, cancel the middle one and reconnect. Deliver the other two once in order.

- [ ] **P019** Steer the current turn · Finish · Session · Needs P018
  - At audit time · Driver consumes steering. No matching public command found. Examples · pi.
  - Prove a correction affects the next tool step before this turn ends.
  - **Pass** · Compare a queued follow-up with a correction during the same scripted turn. The correction arrives first and is recorded once.

- [ ] **P020** Fork from history · Finish · Session · Needs P016
  - At audit time · Native conversation can branch internally. Examples · Codex, Claude Code, Grok Build, pi.
  - Expose a branch picker and verify parent and child diverge.
  - **Pass** · Branch at an earlier turn and resume each branch after restart. Messages on either branch stay out of the other.

- [ ] **P021** Rewind conversation · Finish · Session · Needs P020
  - At audit time · Adapter rollback only. Examples · Claude Code, Grok Build, Gemini CLI.
  - Show the target turn and distinguish history from file restoration.
  - **Pass** · Rewind a conversation containing an edit. The next request omits later messages and file bytes remain unchanged unless restore is explicitly selected.

- [ ] **P022** Compact manually · Finish · Session · Needs P016, P024
  - At audit time · Driver summarizes its conversation. Examples · Codex, Claude Code, Grok Build, pi.
  - Expose summary instructions and context before and after.
  - **Pass** · Compact with a custom instruction, resume, then inspect the next model request. It contains the summary and preserves unresolved decisions.

- [ ] **P023** Automatic context management · Build · Session · Needs P022
  - At audit time · No end-to-end threshold policy found. Examples · Claude Code.
  - Reserve tool space, summarize before overflow and retain constraints and pending work.
  - **Pass** · Force a small context limit. The next call fits, keeps the active task and completes a pending tool result exactly once. A failed summary leaves history readable.

- [ ] **P031** Ask a side question without changing context · Build · Session · Needs P020
  - At audit time · Separate ask starts a different session. Examples · Codex, Claude Code, OpenCode.
  - Fork a read-only view and discard or promote the answer.
  - **Pass** · Discarding a side answer leaves the parent context unchanged. Promoting it adds just the chosen answer once.

- [ ] **P033** Switch models mid-session · Finish · Session · Needs P016, P032
  - At audit time · Driver and thread model controls exist below botui. Examples · Codex, Grok Build, OpenCode, pi.
  - Expose capabilities, select a model and preserve the thread.
  - **Pass** · Switch between two advertised models and inspect the next request. Reject an unavailable model without losing history or the previous selection.

- [ ] **P034** Reasoning effort · Finish · Loop, TUI · Needs P033
  - At audit time · Supported through selected adapters. Native rejects effort. Examples · Codex, Claude Code, Grok Build.
  - Map supported values, test the outbound request and refuse unsupported choices.
  - **Pass** · Change effort for one supported model, then switch to one without effort. No invalid option reaches the provider.

- [ ] **P035** Automatic routing and specialist models · Finish · Session · Needs P034, P042
  - At audit time · Presets choose workers. No automatic router found. Examples · Grok Build, Gemini CLI, Aider.
  - Route by task, availability and price with a visible override.
  - **Pass** · Simulate unavailable and over-budget models. Show the reason for the fallback and honor a permitted explicit choice.

## 2. Complete daily coding work

L · Roadmap milestones 5, 7, 8, 13. Finish a real change in a dirty project, including test, delegated work, review and recovery.

- [ ] **P004** Run builds and tests · Verify · Loop · Needs F05
  - At audit time · Shell streams bounded output and supports timeouts. Examples · Codex, Claude Code, OpenCode, pi, Aider.
  - Keep exit code, working directory and output across reconnect.
  - **Pass** · Run a passing build and a failing test. Preserve nonzero status, final output and the correct project through reconnection.

- [ ] **P005** Long-running terminals and jobs · Build · Loop, Session · Needs P004, P040
  - At audit time · Shell descendants stop at command end. Examples · Codex, Claude Code.
  - Give a dev server an ID, interactive input, logs, ports and stop control.
  - **Pass** · Disconnect while a server runs, reconnect, send input and stop it. Its port becomes free and no orphan process remains.

- [ ] **P006** Fetch a URL · Verify · Loop · Needs F05
  - At audit time · Text extraction and permitted destinations. Examples · Claude Code, OpenCode.
  - Show rejected hosts and truncation.
  - **Pass** · A permitted page returns bounded text. A redirect to a denied destination fails without returning its contents.

- [ ] **P007** Web search · Finish · Loop · Needs P006, P038
  - At audit time · Requires an external search program. Examples · Codex, Claude Code, OpenCode.
  - Offer a configured provider with source links, policy and failure reporting.
  - **Pass** · Return a result with its source URL. Disabled, malformed and timed-out searches produce distinct outcomes and never invent results.

- [ ] **P008** Language server navigation · Build · Session · Needs P001
  - At audit time · Text search only in native catalog. Examples · Claude Code, Copilot.
  - Find definitions, references and diagnostics in a multi-package project.
  - **Pass** · Navigate an imported symbol to its definition, rename it and refresh diagnostics. A missing server leaves text search available.

- [ ] **P009** Repository map · Build · Session · Needs P001
  - At audit time · Agent can inspect a tree manually. Examples · Aider.
  - Rank symbols under a token budget and refresh after edits.
  - **Pass** · The map stays within the selected limit and excludes ignored files. A deleted symbol disappears on refresh.

- [ ] **P010** Notebook cells · Build · Loop · Needs P002, P045
  - At audit time · Raw file edits only. Examples · Claude Code.
  - Edit one cell while preserving metadata and unrelated outputs.
  - **Pass** · Round-trip a mixed notebook, compare unrelated cell outputs and reject a missing cell ID without changing the file.

- [ ] **P011** Lint, test and repair workflow · Finish · Session · Needs P004, P040
  - At audit time · Agent can invoke checks in the shell. Examples · Aider.
  - Discover configured checks, bound retries and attach failing output.
  - **Pass** · Repair a seeded lint failure and rerun checks. A permanently failing test stops at the configured bound with the failing command visible.

- [ ] **P012** Attach files, selections and ranges · Finish · Session · Needs P001, P038
  - At audit time · Paste text or send a path for the agent to read. Examples · Codex, OpenCode, Aider.
  - Resolve mentions on the daemon, preview ranges and remove them before send.
  - **Pass** · Select a remote range and inspect the request. Only selected lines arrive. A removed or unauthorized file contributes no content.

- [ ] **P013** Image or screenshot prompt · Build · Session, Loop · Needs P012
  - At audit time · TUI sends empty attachments. Native driver rejects them. Examples · Codex, Claude Code, pi.
  - Paste an image, resume it remotely and reject unsupported models before upload.
  - **Pass** · Check image bytes through the client, wire and model fixture. A rejected attachment sends no bytes and a retry does not duplicate it.

- [ ] **P014** Drive a browser and inspect results · Build · Session · Needs P005, P013, P040
  - At audit time · Fetch and an external human-operated browser. Examples · Codex, Claude Code, Grok Bot.
  - Run a UI test, inspect DOM and console, attach a screenshot and allow takeover.
  - **Pass** · Reproduce a fixture UI error and verify the fix with a screenshot and console capture. While a human has control the agent cannot click.

- [ ] **P025** Project instructions · Finish · Session · Needs P001, P038
  - At audit time · Trusted root takes AGENTS.md or CLAUDE.md. Examples · Codex, Claude Code, Gemini CLI, Copilot.
  - Merge global and nested guidance with precedence, trust and source display.
  - **Pass** · For conflicting root and nested instructions, show which wins for the touched file. Untrusted or unrelated directories do not contribute rules.

- [ ] **P026** Initialize project rules · Build · CLI · Needs P025
  - At audit time · Manual file creation. Examples · Codex, Claude Code.
  - Generate a proposed file and preserve existing instructions.
  - **Pass** · Preview, reject and then accept a proposed rule file. Repeating initialization does not duplicate existing instructions.

- [ ] **P027** Durable personal or bot memory · Verify · Memory · Needs F05
  - At audit time · Named bots get priming, editable files, pin, forget and export. Examples · Codex, Claude Code, Grok Build, Grok Bot, Gemini CLI.
  - Confirm scope across two bots and verify deletion on next turn.
  - **Pass** · Pin, edit, export, import and forget a fact. Priming reflects each change and the second bot never receives a private fact.

- [ ] **P028** Automatic project recall in plain sessions · Build · Memory, Session · Needs P027, P025
  - At audit time · Bot memory belongs to a named bot. Examples · Claude Code.
  - Add opt-in project scope, provenance, exclusions and reset.
  - **Pass** · After opt-in, resume a new session on the same project and recall an approved fact. A different project and a reset session do not receive it.

- [ ] **P052** Delegate to specialized workers · Verify · Session · Needs P037
  - At audit time · Bot task workers have separate threads and presets. Examples · Codex, Claude Code, Grok Build.
  - Verify worker restrictions and independent histories on every supported adapter.
  - **Pass** · Two workers use different profiles and private histories. A child requesting a wider tool set receives a refusal.

- [ ] **P053** Delegate from an ordinary coding session · Build · Session · Needs P052, P044, P041
  - At audit time · Plain native sessions lack bot tools. Examples · Codex, Claude Code, Grok Build.
  - Start a scoped child without first creating a named bot.
  - **Pass** · Delegate from an ordinary session, inspect the child result and cancel a second child. Neither creates a persistent bot or widens the parent policy.

- [ ] **P055** Track tasks, dependencies and progress · Verify · Session · Needs F05
  - At audit time · Durable tasks, start and finish dependencies, reports and decisions. Examples · Claude Code, Grok Build, Grok Bot.
  - Recover the graph after restart and reject cycles.
  - **Pass** · Gate one dependent start and another completion. Failure or cancellation keeps dependents waiting. Retrying a report does not release them twice.

- [ ] **P054** Agent teams and handoffs · Finish · Session · Needs P053, P055
  - At audit time · Nested workers, bot handoff and parent messages. Examples · Claude Code, Grok Build, Grok Bot.
  - Add peer coordination, shared claims, cancellation propagation and conflict handling.
  - **Pass** · Race two claims for one task, transfer ownership and cancel the parent. One claim wins, updates reach the right peers and the children stop.

- [ ] **P056** Ask structured questions · Finish · Session · Needs P016
  - At audit time · Bot decisions can be answered asynchronously. Examples · Claude Code.
  - Expose the same controls in plain sessions and resume exactly once.
  - **Pass** · Answer an options question from another client after reconnect. A repeated reply never starts another turn.

- [ ] **P057** Background supervision · Verify · TUI · Needs P056, P055
  - At audit time · Detached runs, status, task tree, pending decisions and notifications. Examples · Codex, Claude Code, Grok Build, Grok Bot.
  - Reconnect from another client and answer a pending decision.
  - **Pass** · Detach during work, reconnect to the task tree and answer a request. The worker continues and pending indicators clear on both clients.

- [ ] **P073** Terminal editing and navigation · Verify · TUI · Needs F05
  - At audit time · Vim composer, multiline text, picker and palette. Examples · Codex, Grok Build, pi, Aider.
  - Preserve narrow layout, keyboard navigation and interrupt behavior.
  - **Pass** · At narrow and wide sizes, edit multiline text, switch tasks and interrupt using the keyboard without losing an unsent draft.

- [ ] **P074** Customize shortcuts and display · Finish · TUI · Needs P073, P024
  - At audit time · Appearance options and fixed actions. Examples · Codex, Grok Build, pi.
  - Expose remapping, accessible themes and configurable usage display.
  - **Pass** · Remap an action and reload the configuration. Conflicts have a visible error and status remains readable without color.

- [ ] **Q01** Prove the daily coding scenario · Qualify · Session, VCS, TUI · Needs F06, P041, P044, P046, P053, P057, P019, P023, P013, P014, P011, P048, P025
  - Start in a dirty project with a screenshot and nested rules. Approve a plan, delegate two conflicting changes, disconnect and reconnect remotely.
  - **Pass** · Review both diffs, keep one, undo the other and rerun tests. Compare pre-existing staged, unstaged and untracked files byte for byte. Repeat with external agent CLIs absent.

## 3. Extend and migrate

L · Roadmap milestones 7, 8, 12, 13. Support reusable behavior across sessions. Keep external agent capabilities separate from native results.

- [ ] **P063** Reusable skills · Finish · Extensions · Needs P025, P040
  - At audit time · Local skill injection in working tree. Examples · Codex, Claude Code, Grok Build, Grok Bot, pi, Gemini CLI, Copilot.
  - Discover project and user skills on demand, show precedence and gate scripts.
  - **Pass** · Two skills with the same name have a deterministic winner. Unselected bodies stay out of context and a changed script needs renewed approval.

- [ ] **P064** Custom slash commands and templates · Build · Extensions, TUI · Needs P063
  - At audit time · Fixed command palette and bot presets. Examples · OpenCode, pi, Gemini CLI.
  - Register named commands with arguments, file context and permissions.
  - **Pass** · Invoke a template with quoted text and a file. The preview matches the request and unauthorized shell substitutions do not execute.

- [ ] **P065** Lifecycle hooks · Build · Extensions · Needs P038, P040
  - At audit time · No general user hook pipeline found. Examples · Codex, Claude Code, Grok Build, Gemini CLI.
  - Add pre-tool, post-tool, stop and session hooks with timeout and denial semantics.
  - **Pass** · Run a successful hook, a refusal and a timeout. A denied operation has no side effects and a hung hook cannot strand the session.

- [ ] **P066** Plugins and distribution · Build · Extensions · Needs P063, P065
  - At audit time · No general package lifecycle found. Examples · Codex, Claude Code, Grok Build, OpenCode, pi, Gemini CLI.
  - Install, pin, inspect permissions, update, disable and uninstall packages.
  - **Pass** · Install a pinned version and reject a modified package. An upgrade requesting broader access requires approval. Uninstall removes commands and hooks.

- [ ] **P067** MCP client and external connectors · Finish · Extensions · Needs P038, P040
  - At audit time · Native driver calls the daemon endpoint. Examples · Codex, Claude Code, Grok Build, Grok Bot, OpenCode, Gemini CLI, Copilot.
  - Support multiple stdio and HTTP servers, auth, discovery, resources, prompts and per-tool control.
  - **Pass** · Connect local and remote servers that share a tool name. Resolve both correctly, read a resource, use a prompt and revoke access during the session.

- [ ] **P068** Expose tools to other agents · Finish · Extensions · Needs P038
  - At audit time · Scoped bot endpoint with tool discovery and calls. Examples · Claude Code.
  - Test grant expiry and caller isolation. Generic access needs separate authorization.
  - **Pass** · Expose only a selected tool to an authorized caller. A second caller and an expired grant cannot read or act on another task.

- [ ] **F07** Deliver the dedicated Codex route · Build · Adapters · Needs F05, P037
  - Implement profile registration and negotiation for the documented fallback. Keep any ACP path independently identified.
  - **Pass** · Verify sign-in failure, streamed tool use, approval, cancellation, restart and resume. Never advertise a bridge as the dedicated adapter.

- [ ] **F08** Test each delegated agent · Qualify · Adapters · Needs F05, P063
  - Exercise a representative ACP agent, Claude and pi with the same capability fixtures. Include a Codex ACP bridge when configured.
  - **Pass** · Record unsupported operations separately. Refuse a restricted pi session when pi requires full access. Verify skill isolation and reconnect behavior per route.

- [ ] **P030** Import rival settings and sessions · Build · Extensions · Needs P016, P063
  - At audit time · Resumes botd sessions. Examples · Grok Build.
  - Import Claude settings and Codex or Claude transcripts with unsupported-field warnings.
  - **Pass** · Import the same fixture twice. Preserve roles and ordering, avoid duplicates and exclude authentication material and executable settings pending review.

## 4. Run unattended engineering work

L · Roadmap milestones 5, 6, 7, 8. Use stable machine-readable results, bounded automation and explicit permission for external effects.

- [ ] **P069** Headless prompt and result · Verify · CLI · Needs F05
  - At audit time · ask accepts stdin and run can wait with an exit status. Examples · Codex, Claude Code, Grok Build.
  - Keep a noninteractive route that never prompts unexpectedly.
  - **Pass** · Pipe a prompt through stdin with no terminal. Capture success, refusal, timeout and failure with predictable exit behavior.

- [ ] **P070** Structured execution and validated result · Build · Wire, CLI · Needs P069
  - At audit time · Query JSON and events exist elsewhere. Examples · Codex, Claude Code.
  - Emit versioned JSONL, accept an output schema and return typed failures.
  - **Pass** · Parse a complete event stream, validate a successful result and force a schema failure. Diagnostics stay off the machine output channel.

- [ ] **P071** Reusable client or agent SDK · Finish · SDK · Needs P070, P075
  - At audit time · Wire clients and separate loop bindings. Examples · Codex, Claude Code.
  - Publish compatibility and demonstrate turn, tool, approval, resume and cancel in each language.
  - **Pass** · Run reconnect and replay fixtures against documented daemon versions. One command ID has one effect. Unsupported versions receive an actionable error.

- [ ] **P058** Persistent goal with completion checks · Finish · Session · Needs P042, P055
  - At audit time · Tasks can persist and agents can mark them done. Examples · Codex, Grok Build.
  - Add explicit success checks, budgets, pause, resume and evidence before stopping.
  - **Pass** · Pause an unfinished goal and resume after restart. A failing completion check cannot mark it done and spending stops at the limit.

- [ ] **P059** Scheduled runs and loops · Build · Automation · Needs P055, P042
  - At audit time · Schedule schema and outgoing notifications are insufficient. Examples · Codex, Claude Code, Grok Build, Grok Bot.
  - Persist due times, timezone, missed-run policy and stop conditions.
  - **Pass** · Cross a daylight-saving transition and a daemon restart. Each intended occurrence runs once, missed runs follow policy and a disabled job stays idle.

- [ ] **P060** Inbound events · Build · Automation · Needs P055, P038
  - At audit time · Signed outgoing webhooks exist. Examples · Claude Code, Grok Bot, Copilot.
  - Authenticate triggers, filter repositories and deduplicate deliveries.
  - **Pass** · Reject invalid or out-of-scope events. Replay one valid delivery across restart and confirm it creates exactly one task.

- [ ] **P061** Reusable workflows and batch fan-out · Finish · Automation · Needs P058, P059, P060
  - At audit time · Task dependencies and workers can be composed manually. Examples · Claude Code, Grok Build, Grok Bot.
  - Save parameterized steps, retry failed items and resume a paused batch.
  - **Pass** · Restart a three-item batch with a single failed step. Retry only that step, preserve completed outputs and stop cancelled work.

- [ ] **P062** Background research workflow · Finish · Session · Needs P007, P052
  - At audit time · Workers can fetch and use a search script. Examples · Grok Build.
  - Run a sourced investigation and return a reviewable report with citations.
  - **Pass** · Verify each citation against a fixture source. An unavailable source appears as an evidence gap and cancellation stops outgoing requests.

- [ ] **P049** Automated pull request review · Build · Automation · Needs P048, P060
  - At audit time · No managed review integration found. Examples · Codex, Claude Code, Grok Build, Copilot.
  - Re-review new commits, deduplicate comments and track outdated findings.
  - **Pass** · Review a fixture pull request twice at the same revision and once after a fix. No duplicate comment appears and resolved findings close.

- [ ] **P050** Issue to branch and pull request · Build · Automation · Needs P044, P060, P011
  - At audit time · CLI tools can be invoked manually. Examples · Claude Code, Grok Build, Copilot.
  - Link issue, isolated checkout, checks, draft PR and approval to publish.
  - **Pass** · Use a test forge. A refusal leaves the remote unchanged. Approval creates one draft with the issue link, exact branch and test evidence.

- [ ] **P051** Monitor and repair CI · Build · Automation · Needs P050, P042
  - At audit time · No first-party CI loop found. Examples · Codex, Claude Code, Grok Build.
  - Reproduce a failure, propose a change, rerun and cap attempts.
  - **Pass** · Recover from a seeded CI failure. Stop on a permanent failure or newer revision and retain the last failing logs.

## 5. Work across clients and teams

XL · Roadmap milestones 7, 10, 11. Implement clients in their own repositories against published interfaces. Get maintainer approval before adding a repository to the project map.

- [ ] **P082** Shared team projects and access · Finish · Wire · Needs P075, P038
  - At audit time · Device roles and bot access rules. Examples · Grok Build, Grok Bot, Copilot.
  - Implement distinct members, team scopes, project sharing, revocation and audit attribution.
  - **Pass** · Give two members different project rights. Revoke one mid-session and verify access ends while each earlier action remains attributable.

- [ ] **P083** Managed enterprise configuration · Build · Wire · Needs P082
  - At audit time · Local configuration and device pairing. Examples · Grok Build, Copilot.
  - Distribute enforced settings and support identity lifecycle, policy audit and retention.
  - **Pass** · Apply a managed policy across clients, refuse a weaker project override, remove a member and verify retention with a test audit export.

- [ ] **P029** Export or share a session · Finish · Wire · Needs P016, P082
  - At audit time · JSON logs and backups serve operators. Examples · Codex, Grok Build, pi.
  - Export a redacted transcript and allow expiring, revocable sharing.
  - **Pass** · Open a redacted export offline. An authorized viewer can use a shared link until expiry or revocation. Secrets never appear in either format.

- [ ] **P076** IDE integration · Build · Clients · Needs P071, P046, P012
  - At audit time · No full editor client verified in audited repositories. Examples · Codex, Claude Code, Grok Build.
  - Send selection, diagnostics and workspace, preview diff and handle approvals.
  - **Pass** · Start from an editor selection, inspect a diagnostic, approve an edit and reopen the same session in botui with the same diff.

- [ ] **U01** Deliver the desktop client · Build · Clients · Needs P071, P046, P057
  - Implement the task inbox, terminal and diff review through published client interfaces.
  - **Pass** · Disconnect and recover the same task, pending decision, selected project and unsent draft on desktop.

- [ ] **P077** Desktop and web clients · Finish · Clients · Needs U01, P082
  - At audit time · Raycast handles a subset. No complete GUI identified here. Examples · Codex, Claude Code, Grok Build, Grok Bot, OpenCode.
  - Provide task inbox, diff, terminal, settings and recovery across clients.
  - **Pass** · Open a desktop task in the web client and apply one decision. Both views converge after reconnect without exposing another member's work.

- [ ] **U02** Deliver a phone inbox · Build · Clients · Needs P071, P057, P082
  - Show pending work and support authenticated decisions, reconnect and device removal.
  - **Pass** · A stale notification cannot approve a superseded request. A revoked phone cannot read the inbox.

- [ ] **P078** Phone access and voice · Build · Clients · Needs U02
  - At audit time · Swift libraries and notifications alone cannot complete this workflow. Examples · Codex, Claude Code, Grok Bot, Aider, Copilot.
  - Approve, dictate, monitor and revoke a device through a supported app.
  - **Pass** · Preview voice transcription before sending. Cancelling leaves no task. Refusing microphone access preserves text entry.

- [ ] **P081** Chat and productivity connectors · Build · Extensions · Needs P060, P082
  - At audit time · No first-party Slack, X, Teams or document workflow found. Examples · Grok Build, Grok Bot.
  - Map channel identity to permissions and preserve threads and approval boundaries.
  - **Pass** · Use test accounts for Slack, X, Teams and a document provider. Reject unauthorized actions and duplicate deliveries. Keep each reply in the originating thread.

## 6. Run in managed environments

XL · Roadmap milestones 5, 10, 11. Cover hosted workflows through explicitly configured infrastructure. Keep local operation available without a hosted account.

- [ ] **P079** Managed cloud coding environments · Finish · Automation · Needs P044, P040, P082
  - At audit time · Self-hosted persistent daemon and Docker deployment. Examples · Codex, Claude Code, Grok Build, Copilot.
  - Provision isolated disposable jobs with repository setup, secrets, caches and artifacts.
  - **Pass** · Run two isolated jobs. The second cannot read the first job's secrets. Retrieve the intended patch after disconnect and verify disposal on expiry.

- [ ] **P080** Persistent computer and human takeover · Build · Clients, Automation · Needs P079, P014
  - At audit time · Persistent service without an agent desktop. Examples · Grok Bot.
  - Provide a scoped computer, live view, pause, human sign-in and resume.
  - **Pass** · Pause for a private sign-in, resume and reconnect. Keep human input out of logs and prevent another owner from seeing the browser profile.

- [ ] **P015** Generate images or video · Build · Loop, Session · Needs P013, P042
  - At audit time · No native media operation. Examples · Grok Build, OpenCode.
  - Gate by model, show cost and retain output as task artifacts.
  - **Pass** · Generate one image and one video with supported test providers. Enforce the spending cap and reject invalid media without leaving a broken artifact.

## 7. Verify the release

L · Roadmap milestones 7, 9, 13. Recheck the entire union on the release candidate before making a public parity claim.

- [ ] **Q02** Compare coding outcomes · Qualify · CLI, SDK · Needs Q01, P070, P071, F07, F08
  - Use identical pinned repositories and prompts for a failing test, refactor, UI correction, overlapping edits, interrupted task, review-only request and denied operation.
  - **Pass** · Run the native route without rival CLIs and evaluate adapters separately. Record versions, model, cost, time, interventions, correctness and policy results. Label incomparable runs and unresolved gaps.

- [ ] **Q03** Decide whether the release meets the baseline · Qualify · CLI · Needs all other IDs
  - Refresh all nine reference inventories, add any missing workflows and rerun every acceptance check against the matched release binaries on supported platforms.
  - **Pass** · Every target has release evidence, no open gaps or unauthorized effects remain, and the comparison includes known limitations. Otherwise record a no-go and reopen the affected IDs. Publication remains a separate decision.
