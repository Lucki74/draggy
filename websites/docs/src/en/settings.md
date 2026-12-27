---
title: "Settings"
description: "Every page of settings, and what each one changes."
section: customize
---

Three groups. **App** is Draggy as a whole, **Chat** and **Code** are each side's own. `/settings` opens the side you are on.

## App

| Page | Holds |
| --- | --- |
| General | Interface language (English, French, Spanish or Russian), the speed and memory line under each reply, and on macOS and in the Linux AppImage, the `draggy` command line tool, which links `draggy` for [`draggy acp`](doc:acp) |
| Appearance | Theme, accent color and text size: see [Appearance](doc:appearance) |
| Updates | The version of Draggy and its parts, **Check for updates**, **Auto-update at startup**, and the **Channel**: **Releases**, or **Main (dev builds)** for the latest dev build as soon as it is out |
| Models | Every installed model, the Hugging Face browser to add more, [context window](doc:glossary#context-window), [compaction limit](doc:glossary#compaction), and an Unload button, plus the image model (local or cloud), image size and the **Side model** |
| Providers | Servers on this computer, API keys, and plan sign-ins |
| Web search | Automatic, Bing, Brave Search, DuckDuckGo, Ecosia, Mojeek, Yahoo or Startpage |
| Statistics | Cost, tokens and replies over time, how much of each plan's limits is used, speed by model, budgets and editable prices. Local replies are priced at the OpenRouter rate of the model they are based on |
| Memory | **Use memory**, **Save on its own**, and what the assistant remembers about you and your projects, which you can add to, edit and delete |
| Data | What is stored, and clearing history |
| Diagnostics | The log folder, and Export diagnostics for bug reports. The export replaces your home folder and user name |
| Extensions | Servers, remote servers and skills |
| Remote access | Pairing a phone or another computer, the devices already paired, and the relay |
| Local API | An OpenAI-compatible API on this computer, off by default |

![Draggy's general settings: language, and the switch that shows speed and memory while it answers.](shot:app-settings-general)

When an answer that took more than a few seconds is ready, or Draggy needs your permission or a reply, and its window is in the background, you get a system notification with the chat's title. Click it to open that chat. **Notify me when an answer is ready** in General turns it off.

## Chat and Code

Each has **Preferences**: its model, thinking mode, web access and custom instructions. Chat adds **Talk** and **Library**. Code adds **Permissions** and **Projects**, where each project keeps its permission mode, its `AGENTS.md` or `DRAGGY.md` and everything you have always-allowed.

The Library page indexes a folder of documents by meaning, so searches in Chat find the relevant passages. Indexing needs an embedding model. Draggy uses the one you chose, or picks one sized to your graphics card and downloads it the first time you add a folder. When a different model takes over, the folders you added earlier are indexed again with it.

Custom instructions are added to every conversation on that side.

Code's Preferences also holds **Subagents** and **Subagent models**. [Subagents](doc:chat-and-code#subagents) explains both.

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
