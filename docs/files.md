---
title: Files a task touched
description: botd keeps no artifact store. A task links to the files its work made or changed, in place on your disk, and the link follows a file you move or rename.
---

> **Not yet available.** File links arrive with artifacts and the archive, in milestone 5. This page is the specification.

botd has no artifact store. The plans, reports, notes and code a bot writes are plain files, in the folders where you would put them yourself, and you open them with the tools you already use. A task keeps a link to each file its work made, changed or was handed. A link is more than a path, so when you move or rename the file, the task still finds it.

## What gets linked

- **Files an agent writes.** When an agent creates or edits a file with its provider's file tools, such as Claude Code's `Write` and `Edit` or Codex's patches, botd links the file to the task the thread serves. The link names the step in the [activity log](./configuration.md#store) that touched it.
- **Files you or a bot attach.** `bot task attach <task> <file>` links any file, and agents attach with the `attach_artifact` tool.
- **Files an agent reads, if you ask.** Reads are many and mostly noise, so they are linked only when `files.link_reads` is on.

A file botd knows is one record, shared by every task that touched it. Each touch records the task, the thread, the step, what happened (created, edited, read or attached) and when. When botd finds a moved file once, every task that touched it sees the new place.

botd does not see files that a shell command writes, such as a build's output or a script's report. A bot attaches those itself when they matter.

## What a link holds

A path alone breaks the first time you tidy a folder. So a link keeps four ways to find the file, each of which survives something the others do not.

| Layer | What botd keeps | Survives |
| --- | --- | --- |
| Path | The last place botd saw the file. | Nothing. It is where botd looks first. |
| File ID | The operating system's own pointer to the file. On macOS, a bookmark, the record behind Finder aliases. On Windows, the volume serial number and the file's 128-bit ID. On Linux, the device and the file handle from `name_to_handle_at`. | A rename or a move within one disk. |
| Tag | A random botd ID written into the file's extended attributes: `user.sh.botd.file` on Linux, `sh.botd.file` on macOS, and an alternate data stream of that name on Windows. | A move to another disk, and copies that keep extended attributes. |
| Fingerprint | The file's size and a BLAKE3 hash of its contents, from the last time botd saw it. | Any move or copy, as long as the contents did not change. |

The tag changes only the file's metadata, never its contents. Git and most sync tools ignore it. Turn tags off with `files.tag = false`, and remove every tag botd wrote with `bot files untag`.

## How botd finds a file

Most of the time botd never has to look. While a task is open, botd watches the folders that hold its linked files, and the operating system tells it about each rename as it happens: FSEvents on macOS, `ReadDirectoryChangesW` on Windows and inotify on Linux. botd updates the path on the spot.

When botd was not running, or the file sits in a folder it does not watch, it works down this list and stops at the first strong match:

1. **The path.** A file is there, and its file ID, tag or fingerprint matches. Done.
2. **The file ID.** On macOS, botd resolves the bookmark, asking it to prefer the file ID over the path. On Windows, it opens the file by ID with `OpenFileById`. On Linux, opening by handle needs a privilege, `CAP_DAC_READ_SEARCH`, that botd never asks for, so there the file ID only confirms the files that the next steps find.
3. **Git.** In a Git project, botd asks Git which renames it recorded since botd last saw the file.
4. **A search.** botd searches the search roots for a file whose tag matches, then whose file ID matches, then whose fingerprint matches. It hashes only files of the same size, so the search reads little. The search roots are the task's project, the folders of the file's other links, the trash, and the folders in `files.search`. botd never searches the whole disk.
5. **The name.** A file with the same name in the search roots is shown as a guess. botd never adopts a guess on its own.

A path match without a strong match is weaker than it looks. If a different file now sits at the old path, and the original turns up elsewhere by its tag, ID or fingerprint, the original wins. macOS bookmarks get this wrong, because they try the path first, so botd checks the bookmark's answer the same way. If nothing better turns up anywhere, the file at the old path is taken as the same file, saved over by an editor (see below), and botd stamps it again.

Every lookup is a step in the activity log, with the layer that found the file.

## What a front end shows

Each linked file is in one of these states:

| State | Means |
| --- | --- |
| Here | The file is where botd last saw it. |
| Moved | botd found it somewhere new and updated the path. The task's history says from where, to where, and how botd knew. |
| Changed | Same file, new contents. This is normal: someone kept working on it. |
| In the trash | botd found it in the trash. |
| Unsure | More than one file could be it, or only a name matched. You pick one with `bot files relink`. |
| Lost | No layer found it. The task keeps its last path, when it was last seen, and its fingerprint. `bot files relink <file> <path>` points it at the right file. |

botd never guesses quietly. A file it is not sure of is shown as unsure or lost, never as here.

## The limits, plainly

- **Many editors save by writing a new file and renaming it over the old one.** The new file has a new file ID. If the editor copies extended attributes, the tag survives; if not, the tag is gone too, and the fingerprint changed with the contents. While botd watches the folder it sees the swap and keeps the link. When it was not watching, the path step above still finds the file, as long as the file was not also moved. A file that is saved this way and then moved while botd is off can be lost. On Windows, editors that save with `ReplaceFile` keep the file ID.
- **Linux cannot reopen a file by its ID without a privilege.** botd recognizes a moved file there, but has to find it by searching first.
- **Moving to another disk makes a new file.** The file ID does not survive. The tag does when the mover keeps extended attributes, as `mv` and Finder do. The fingerprint does when the contents did not change.
- **Some disks hold no extended attributes**, such as FAT and exFAT drives and some network shares. Files there have no tag.
- **Copies carry the tag.** When two files claim one tag, botd keeps the one whose file ID matches, and otherwise marks the link unsure.
- **Git rewrites files on checkout**, which drops their file IDs and tags. In a Git project, the path, Git's renames and the fingerprint do the work.

## The archive keeps text, not copies

botd does not copy your files. A link points at the real file, and a task that is archived keeps its links. For search, the task index keeps the text botd read from linked Markdown and text files when it linked them or saw them change, so `search_tasks` and `bot tasks search` still find an archived task after its file is gone. Opening the file needs the file.

## Files on other machines

A link belongs to the daemon whose disk holds the file, and names it by address, such as `chief@owen-mac`. Another daemon or a front end on another machine sees the file's name, path, state and fingerprint, and asks that daemon to open or read it.

## Commands and tools

```sh
bot files [task]                  # a task's files and their states
bot files check [task]            # look for every file now, and report what moved
bot files relink <file> <path>    # point a link at the right file
bot files forget <file>           # drop the link; the file stays
bot files untag [--all]           # remove botd's tags from files
```

Agents see each file's current path and state in `read_task`. Front ends get the file records in a task's snapshot, and these events as they happen: `file.linked`, `file.moved`, `file.changed`, `file.lost` and `file.found`. They are written into the [wire protocol](./protocol/frames.md) with the rest of milestone 5's task events.

## Settings

The `[files]` table in `config.toml`. It is not in the [configuration reference](./configuration.md) until milestone 5 adds it to the schema.

```text
[files]
tag = true             # write a botd tag into each linked file's extended attributes
watch = true           # watch the folders of open tasks' files for renames
link_reads = false     # link files an agent only reads
search = []            # more folders to search for a moved file, such as "~/Documents"
fingerprint_limit = "1GiB"  # larger files get no fingerprint
```

Watching is listed in `botd status` with the folders it covers. Archived tasks are not watched; their files are looked up when you open the task, or with `bot files check`.

## Decisions for the owner

Each line is a choice this draft made, with the alternative.

- botd keeps no copy of a linked file, only its fingerprint and, for text, what the search index needs. The alternative, which the spec said before, is a copy stored by content hash for every attached file.
- Tags are on by default. The alternative is off by default, which loses files moved to another disk or saved over and then moved.
- Reads are not linked by default. The alternative links every file an agent reads.
- The search never covers the whole disk, only the search roots. The alternative is a system index such as Spotlight, Windows Search or `locate`, which could be added as an extra step.
- A name match is only ever a guess. The alternative adopts a lone name match in the task's own project.

## Left out

Each could be added later: Spotlight, Windows Search or `locate` as a search step; Windows object IDs and Distributed Link Tracking, which follow files across disks on one network; linking files a shell command wrote, found from Git's status at the end of a turn; and following files on a disk that is not mounted.
