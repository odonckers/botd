---
title: Talking to a bot together
description: "Several people talk to one bot: each on their own, and together in a group chat, with what each person may see held by botd and not only by the bot's instructions."
---

> **Planned for milestone 10.** This page describes chats with a bot as they will work. Today a daemon has one person, its owner. [Status](https://github.com/odonckers/botd/blob/main/ROADMAP.md#status) says what works today.

A household shares its bots. Each person talks to `ledger` on their own, from their own phone or terminal, and the family can also talk to it together: one chat with the parents, the kids and the bot, where anyone can ask and everyone sees the answer. This page adds both. It builds on members and their access, which [Working across machines](./machines.md#bots-a-team-shares) plans for milestone 10.

A chat has one bot and one or more people. It is not a chat between bots: a bot in a chat can still reach other bots, as its own `[access]` allows, and brings back what they say.

```mermaid
flowchart LR
  subgraph nas["botd on the home server"]
    ledger["ledger"]
    direct1["chat: Owen and ledger"]
    direct2["chat: Mia and ledger"]
    group["chat: the family and ledger"]
    ledger --- direct1 & direct2 & group
  end
  owen["Owen, in the TUI"] --> direct1
  owen --> group
  ana["Ana, on her phone"] --> group
  mia["Mia, in a launcher"] --> direct2
  mia --> group
```

## Chats

- **A chat is a thread of a bot with people in it.** Its members are people on the daemon, each with their own address, such as `mia@nas`. A chat with one person is a direct chat. A chat with more is a group chat. A bot has as many chats as people start, beside its standing thread, which still coordinates its tasks and workers.
- **Anyone who may message a bot can talk to it alone.** A member whose level in the bot's `[access] people` is `message` or more opens a direct chat by sending it a message. Each person's direct chat is their own, and talking to `ledger` never means waiting behind someone else's question.
- **A group chat is made on purpose.** A member who may message the bot starts one with a title and the people in it, as `bot chat new ledger --title Family --with ana,mia,leo`. Everyone added must also be allowed to message the bot, or the request is refused and says who is not. Members can add people under the same rule, and leave. An owner can archive a chat.
- **Chats run side by side.** Each chat is its own thread with its own turns, so Owen's question and Mia's are answered at once, within the session cap of the bot's provider. One chat runs one turn at a time.
- **Messages that come during a turn wait for the next.** When three people write while the bot is still answering, their messages go into its next turn together, in order, each with its author. The bot answers the conversation once, not each line.
- **Hand work to the bot from a chat.** A member with `task` can turn a request into a task. The task goes to the bot's standing thread like any other, and the chat it came from is told when it is done.

## When the bot speaks

In a direct chat the bot answers every message. In a group chat people also talk to each other, and a bot that answered every line would be noisy and spend a model call on each. So a group chat's `reply` setting says when the bot takes a turn:

| `reply` | The bot takes a turn when |
| --- | --- |
| `mentioned` (default) | a message names it, as `@ledger` or its name at the start of a line, or answers one of its messages. |
| `every` | any message arrives. The bot may choose to stay quiet, and a turn where it says nothing is still a step in the log. |
| `never` | nobody asks it. The bot reads along, and members talk to each other with the bot's record beside them. |

Messages the bot did not answer are still part of the chat it reads on its next turn, so `@ledger what do you think?` after a long talk between Owen and Ana works.

## Who said what

- **Every message names its author.** The daemon sets each message's origin from the member and device that sent it, as the wire protocol does today. A member cannot write as someone else, and neither can the bot.
- **The bot knows who is in the room.** Each turn tells the bot who is in the chat, who wrote each message, and what each person may see. Its soul says how it speaks to each of them.
- **A turn acts for the people it answers.** A turn that answers messages from Ana and Mia acts for both. Its `on_behalf_of` starts with the author of the first message it answers, and the turn's record lists every message it took.

## What each person may see

Instructions are not a lock. A bot told "show the kids only totals" can be talked around by a clever kid. So botd holds the limit with tools and memory, and the soul is only how the bot phrases what it may say.

- **A person's reach on a bot.** A bot file can give a person, or every member, a narrower reach than the bot's own: the kinds of tool and the folders the bot may use when it acts for them.

  ```toml
  # bots/ledger.toml
  [access.people]
  ana = "decide"
  mia = "message"
  leo = "message"

  [people.mia]
  tools = ["read"]
  folders = ["~/budget/shared"]

  [people.leo]
  tools = ["read"]
  folders = ["~/budget/shared"]
  ```

  In Mia's direct chat, ledger reads only `~/budget/shared`, where it keeps the totals you chose to share. It has no tool that could open the bank exports.
- **A group chat gets the narrowest reach in the room.** A group chat's turns run with what every member of the chat may have: the tools each allows, and only the folders each allows. With Mia in the family chat, ledger answers it as it would answer Mia. Owen asks about a single charge in his own chat.
- **Memory follows the room.** What a bot remembers from a chat is kept for the people in that chat. A turn recalls only memories every member of the chat may read: what ledger learned in Owen's direct chat stays out of the family chat. The memory protocol already names who reads, and gains the people a memory is for when it is written.
- **Only botd's own loop runs these chats.** botd never emulates a limit. A chat with anyone but the owner runs only on a harness that holds folder limits, which botd's own loop does. A daemon with more than one member already refuses a plan login, so these chats run on the household's API key.

## Who reads a chat

- **A chat's members read it, live.** Each member's front end follows the chat as a subscription and shows the same messages, with the same authors, as they arrive: Owen in the TUI, Ana in an app, Mia in a launcher.
- **Owners can read every chat.** The owner holds the machine, the store and the log, so a chat hidden from them would be a promise botd cannot keep. Every member's front end says so on each chat, as "Owen can read this chat". A member who is not an owner reads only the chats they are in, and `read` on a bot means its standing thread and its tasks, not other people's chats.
- **The log keeps the rest.** Each message and each turn is a step in the activity log, under the bot, with its chat and its origin, so `bot log --from mia@nas` shows what Mia asked and what ledger did for her.

## Decisions in a chat

A question or an approval the bot raises in a chat shows in that chat, and goes into the decision queue of every member of the chat with `decide` on the bot, and of the owners. Other members see that it waits and who can answer it. When Leo asks ledger to buy something, he sees that it waits for Owen or Ana. The first answer counts, and the chat shows who gave it.

## In the protocols

- **Wire protocol.** A thread's role gains `{"type":"chat","bot":id,"members":[address,…],"reply":…}`. New commands create a chat, add and remove its members, set `reply`, and archive it. The shell sends a connection only the threads its member may read. Messages need no new field, since the daemon already sets their origin from the connection.
- **Memory protocol.** `remember` gains the people a memory is for, and `prime` names every reader of the turn, so a memory server built for many readers recalls only what all of them may see.
- **Architecture spec.** `.ael/net/federation.k` gains the chat as state of the engine, and invariants that a chat's turns never reach past the narrowest reach of its members, and that a turn recalls only memories every member may read. The spec change waits for the maintainer's yes.

## Order of work

A household needs none of the daemon links, so this work can come early in milestone 10:

1. Members, devices and `[access] people`, as [Working across machines](./machines.md#bots-a-team-shares) plans.
2. Direct chats: one thread per member and bot, batched messages, origins, and the shell filtered by member.
3. Reach per person, held by botd's own loop, and memory kept for the people in the room.
4. Group chats: `reply`, adding and leaving, decisions in a chat, and the TUI and the client packages showing authors.
5. Daemon links, linked chats and the rest of milestone 10.

## Later

- People from a linked daemon in a chat, such as a friend's address on their own botd.
- Typing and read marks, as ephemeral frames that are never stored.
- More than one bot in a chat.
