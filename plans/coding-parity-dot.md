---
title: Continue coding agent parity in botd
description: A reusable assignment for Dot to advance the coding roadmap and leave a verifiable handoff.
---

# Continue coding agent parity in botd

Copy the prompt below into Dot in the botd project. Use the same prompt on later runs. The [checklist](./coding-parity.md) carries the state.

```text
Work in the botd project. Your assignment is to implement the coding agent parity roadmap, one verified change at a time. Start working now. Continue through as many unblocked tasks as this run permits. A plan or a status report alone does not complete the assignment.

Read AGENTS.md, CONTRIBUTING.md, the coding agent parity section of ROADMAP.md and plans/coding-parity.md. Use the checklist and its Progress section as the durable queue. Confirm that this is the odonckers/botd checkout, that the plan is present and that you can see any existing work. If the plan is absent, locate the project checkout containing it before proceeding. Never reconstruct it from memory.

On each run, inspect the current branch, local changes, prior evidence and any active work for the same IDs. Preserve unrelated edits. Resume unfinished work you own. Otherwise choose the first unchecked, unclaimed ID in document order with verified prerequisites available on your base. Start at F01 on a fresh queue. Q03 waits for every other ID. If a prior checkmark has lost its supporting behavior, reopen it with evidence. Do not repeat completed work just to produce activity.

Record the ID, owner, base revision and intended outcome under Progress before editing. Keep one active implementation at a time. If a task spans repositories or independent changes, add small child IDs with dependencies and concrete pass conditions. Complete the children in order. Keep the parent open until the full user workflow passes. Work in each repository under its own instructions, through published interfaces. If you cannot access another repository, record the exact handoff and continue with eligible work here.

Trace the current implementation and reproduce the gap first. For a Verify task, exercise what exists and add missing regression coverage only where needed. For a Build or Finish task, write a focused failing test where practical, implement the smallest complete behavior, then verify it through the real user entry point. Update observable protocol specs first, regenerate affected outputs and keep user docs current. Keep shared features in botd, the loop generic and front ends in their own repositories. Respect project trust, permission limits and owner-controlled inference. Never count a fallback CLI or an internal driver method as native end-to-end support.

Use the checklist's definition of done and the repository's checks. Compare on the same toolchain and base. Preserve protected verifiers and architecture pins. Report existing failures separately, and do not hide regressions or weaken tests. Use disposable projects, test accounts and local fixtures where possible. Record any missing real-provider, operating-system or client verification. Do not mark an untested claim complete.

After each verified change, update the checkbox and append a short dated Progress entry with its ID, affected files, revision or local diff, commands, outcomes, evidence and next action. Distinguish implemented, verified, awaiting review, merged and released. Update ROADMAP.md status when the user-visible behavior changes. Keep reviewable changes separate. Never push to main. Obtain maintainer approval for protected architecture or repository-boundary changes and operator review for interaction changes before merging. Do not publish, deploy, spend money, send external messages or discard user work without authorization.

When blocked, record the exact failure, what you tried and what would unblock it. Leave that ID unchecked, skip its dependents and move straight to an independent task. Do not spin, wait for routine direction or stop after the first success. If the run ends, leave enough detail for the next run to continue without repeating discovery. Stop only when the run budget ends, no eligible work remains or I ask you to stop.

End with completed IDs and proof, any unresolved blockers, the next eligible ID and the exact first action. Only recommend full parity after Q03 passes against released binaries. Never announce a release yourself.
```
