---
title: "Settings"
description: "Every page of settings, and what each one changes."
section: customize
---

Five groups: **App**, **AI models**, **Chat and Code**, **Knowledge and tools** and **Safety**. The search box above them finds a setting by its name or by an everyday word for it. `/settings` opens the Chat or the Code page, whichever side you are on.

## App

| Page | Holds |
| --- | --- |
| General | Interface language (English, French, Spanish or Russian), the speed and memory line under each reply, and on macOS and in the Linux AppImage, the `draggy` command line tool, which links `draggy` for [`draggy acp`](doc:acp). Under **Updates**: the version of Draggy and its parts, **Check for updates**, **Auto-update at startup**, and the **Channel**: **Releases**, or **Main (dev builds)** for the latest dev build as soon as it is out |
| Appearance | Theme, accent color and text size: see [Appearance](doc:appearance) |
| Usage and costs | Cost, tokens and replies over time, how much of each plan's limits is used, speed by model, budgets and editable prices. Local replies are priced at the OpenRouter rate of the model they are based on |
| Data | What is stored, and clearing history |
| Remote access | Pairing a phone or another computer, the devices already paired, and the relay |
| Diagnostics | The log folder, and Export diagnostics for bug reports. The export replaces your home folder and user name |

![Draggy's general settings: language, and the switch that shows speed and memory while it answers.](shot:app-settings-general)

When an answer that took more than a few seconds is ready, or Draggy needs your permission or a reply, and its window is in the background, you get a system notification with the chat's title. Click it to open that chat. **Notify me when an answer is ready** in General turns it off.

**Keep the computer awake** in General stops it from sleeping on its own while a reply or a routine is running. It is off unless you turn it on, and closing the lid still puts the computer to sleep.

## AI models

| Page | Holds |
| --- | --- |
| Providers | Servers on this computer, API keys, and plan sign-ins |
| Models | Every installed model, the Hugging Face browser to add more, [context window](doc:glossary#context-window), [compaction limit](doc:glossary#compaction), and an Unload button, plus the image model (local or cloud), image size and the **Side model** |
| API | An OpenAI-compatible API on this computer, off by default |

## Chat and Code

| Page | Holds |
| --- | --- |
| Chat | Chat's model, thinking effort, web access and custom instructions |
| Code | The same for Code, plus **Subagents**, **Subagent models** and language servers. [Subagents](doc:chat-and-code#subagents) explains the first two |
| Talk | The voice, its speed and how you speak to Draggy: see [Voice mode](doc:voice) |
| Projects | Each project's name, folder, permission mode and `AGENTS.md` or `DRAGGY.md` |
| Routines | Tasks that run on a schedule |
| Hooks | Your own commands that run around tool calls: see [Permissions](doc:permissions) |

Custom instructions are added to every conversation on that side.

## Knowledge and tools

| Page | Holds |
| --- | --- |
| Web | Which search engine to use, the agent's browser and what it may do there, and research: whether the model may start it, how long it may run, and when its saved pages and notes are deleted |
| Documents | **Use my documents**, the folders to search, and the embedding model |
| Memory | **Use memory**, **Save on its own**, and what the assistant remembers about you and your projects, which you can add to, edit and delete |
| Extensions | Servers, remote servers and skills |

The Documents page indexes a folder of documents by meaning, so searches in Chat find the relevant passages. Indexing needs an embedding model. Draggy uses the one you chose, or picks one sized to your graphics card and downloads it the first time you add a folder. When a different model takes over, the folders you added earlier are indexed again with it.

## Safety

| Page | Holds |
| --- | --- |
| Permissions | The mode new projects start in, the risk model of **Smart**, and what is always or never allowed: see [Permissions](doc:permissions) |
| Sandbox | Whether commands run in a sandbox, which one, and what is installed in it: see [Permissions](doc:permissions) |

## Remote access {#remote-access}

Open `Settings → Remote access`, click **Pair a device**, then scan the QR code with your phone's camera or open the link on the other device. A code works once and expires after 10 minutes. The computer has to stay on with Draggy open while you use it from elsewhere.

A phone gets four tabs: **Chat**, **Code**, **Models** and **Extensions**. On a laptop, the sessions sit beside the conversation. From either one you can:

- Start, continue and stop chats and code sessions, attach photos, and change the model, effort and permission mode.
- Read a project's files, review its changes, commit them and switch branches.
- Use a terminal in the project folder.
- Turn your MCP servers and skills on or off.

When the agent needs permission, any paired device can answer **Allow once**, **This session** or **Deny**. Settings, API keys and **Always allow here** stay on the computer.

**Revoke** removes one device and **Revoke all** removes every device. Turning off **Allow remote access** closes the connection.

Messages are end-to-end encrypted and the relay only sees ciphertext. Draggy uses `relay.draggy.org`, or a relay you host yourself, set under **Advanced**. The relay also serves the small page that opens the connection, so use one you trust.

## The local API

It listens on loopback only, at `127.0.0.1:11500` unless you change the port. Requests need the key, sent as a Bearer token or in `x-api-key`. A request with an `Origin` header, which is what a web page sends, is refused unless you list that origin under **Access**. The same section can let the Ollama routes work without the key. It serves `/v1/chat/completions`, `/v1/completions`, `/v1/embeddings`, `/v1/responses`, `/v1/messages`, `/v1/models` and the Ollama routes under `/api`.
