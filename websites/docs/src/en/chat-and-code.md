---
title: "Chat and Code"
description: "Two sides, each with its own history, model and settings."
section: use
---

<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>X</kbd> (<kbd>⌘</kbd><kbd>Shift</kbd><kbd>X</kbd> on macOS) switches between them.

Nothing set on one side reaches the other. Code works inside one folder and shows every change as a diff.

|  | Chat | Code |
| --- | --- | --- |
| Conversations | Chat history, in [projects](doc:chat-projects) if you like | Sessions, one list per project |
| Files | What it wrote for you | The project folder |
| Model | Its own | Its own, or the same as Chat |
| Tools | Web, browser, documents | Files, commands, code, git, plans |
| Voice | Talk | Not here |

## The composer

| Control | Does |
| --- | --- |
| Off / Low / Medium / High / Max | How hard the model thinks. Off turns reasoning off rather than asking for less. |
| On / Off | Whether it may use the web. |
| Model name | The model answering. <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>I</kbd> (<kbd>⌘</kbd><kbd>Shift</kbd><kbd>I</kbd> on macOS) opens the model menu. **Add to favorites** lists a model under **Favorites** in that menu. |
| No limits | Removes the safety rules from this chat's system prompt. See below. |
| Context wheel | How full the window is. Click for the breakdown. |

Type `/` for slash commands: `/new`, `/model`, `/compact`, `/settings`, `/web`, `/think`, `/voice`, `/files`, `/image`, or any enabled [skill](doc:glossary#skill). `/permissions`, `/memory` and `/init` work in Code only.

An image you paste or attach shows as a card in the composer, and you can remove it before you send.

**No limits** asks you to confirm first, because replies can then be harmful, offensive or false. It removes the safety rules from that chat's system prompt only. With a cloud model, the model or its provider can still refuse. With a local model, Draggy also looks on Hugging Face for a build of it with its refusals removed and offers to download it. When there is none, **Build** makes one on this computer with Heretic: it downloads the model's full weights and several GB of Python tools, needs a GPU that can hold the full model, and can take an hour or more. **Use the prompt only** skips the download.

## Interactive questions

When the model needs you to pick or explain something, it asks in a card in the chat. You pick one answer or several, or type your own. A question in several parts has a bar to go to the next part, submit or skip.

## Watching tool calls

Each tool call shows up while the model is still writing it, with its name and its arguments as key and value rows. A long file write streams into a small box that follows the newest line. When a call finishes, a muted line says what came of it, such as the number of results or lines. Read-only tool calls run in parallel. When the reply ends, the work of the turn folds into one summary row, and a click opens it again. The steps stay with the chat when you reopen it.

A turn has no limit on tool calls. It runs until the model answers or you stop it. A [subagent](doc:glossary#subagent) still stops after 75 model requests, and a model on [colibri](doc:glossary#colibri) after 6.

## Subagents {#subagents}

The model can hand a task that stands on its own, such as a broad search, to a subagent. A subagent starts with an empty context and only the tools the model gives it. It cannot edit files or run commands unless the model allows it, and never in plan mode. It sends back a summary, not its steps. Each one shows as a card in the reply. **Stop subagent** on the card stops that subagent alone, and the reply carries on without it. **Open conversation** on the card shows what the subagent is doing. While it runs you can type a message to it there, and it reads the message after its current step. Once it ends, its conversation is read only.

`Settings → Code → Subagents` turns them off, and sets how many run at once and how many one reply may start, with no limit by default. One that may edit files runs alone. With a model on this computer they run one at a time.

Below it, **Subagent models** has three rows, **Weak**, **Medium** and **Strong**, each set to a provider model. The model picks a row for each subagent, a weak one for a simple lookup or a strong one for hard reasoning. A row left at **Same as active model** runs the chat's own model. Draggy runs one of its own models at a time, so only provider models are listed.

## Queueing messages

While a reply is generating, type a follow-up and press <kbd>Enter</kbd> to steer: the note goes into the running reply. Press <kbd>Ctrl</kbd>+<kbd>Enter</kbd> to queue it for the next turn, or <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd> to interrupt and send now. On macOS, press <kbd>⌘</kbd> instead of <kbd>Ctrl</kbd>. Queued messages are saved, so they survive a restart. A steer note can be taken back with **Take back and edit** before the next turn, then changed.

## Rewinding to a message {#rewind}

**Rewind to here**, on a message you sent, takes the chat and its files back to that message. A preview lists the files that will change. **Rewind** applies it.

The file changes made after the message are undone, and its reply is cleared, as if you had stopped it before it answered. The old reply and everything after it stay behind that reply's version arrows. Only changes made through the agent's file tools are undone. What a command did, such as `npm install`, stays.

A file changed outside the chat since then is marked **Edited outside the chat**, and the button becomes **Overwrite and rewind**, because rewinding replaces your edit. If a change can no longer be undone, the rewind is refused and nothing changes. The button is off while a reply is being written.

Saving an edit to a message you sent also rewinds to it: the file changes made after it are undone, then the edited message is sent. When there are changes to undo, the same preview opens first and nothing changes until you confirm it. The earlier wording and everything after it stay behind the message's version arrows. Editing is off while a reply is being written.

**Fork chat from here** copies the chat up to a message into a new chat instead. Changes made in the original chat cannot be undone from the copy.

## Drawings and 3D scenes {#drawings}

Ask for a chart, a card, a page layout or a 3D scene, and the model can draw it right in the chat. A drawing runs apart from the rest of Draggy and loads nothing from the web.

On Linux and macOS, buttons and moving parts in a drawing work. On Windows they are off for now: a 3D scene stands still there, and you can turn it by hand.

## Exporting chats

**Export…** in the session menu in the sidebar opens **Export chat**. Pick a **Format**, Markdown (`.md`), HTML (`.html`) or PDF (`.pdf`), and whether to **Include tool calls** and **Include thinking**. The file also holds the code diffs and the generation metrics.

**Session file**, under **More**, saves one archive with everything the chat shows: every message and its earlier versions, the tool results, attachments, and the contents of files the agent read or changed. It leaves out API keys, settings, permissions you granted and the copies kept for Undo. Check the archive before you share it, because it holds what those files held. **Open a chat from a session file (.draggy-session)**, a button at the top of the sidebar, opens one.

## When a conversation gets long {#long-conversations}

When a reply reaches the context limit and the model has room, Draggy moves the window up to the next size and keeps writing. When the free space falls to a quarter of what the model can hold, or to 50,000 tokens on a large window, Draggy folds the older part of the conversation into a summary, and the conversation carries on. Instructions, tools, memory and skills count toward that point. For paid cloud models, it is capped at 64,000 tokens unless you set a limit. When a provider does not say how much its model can hold, Draggy folds at that cap, at your limit, or after the provider turns a message down as too long. A server that cuts the conversation short without saying so never turns one down, so give it a limit.

`/compact` does it now. `/compact-limit 20k` moves the point, and `auto` puts it back.
