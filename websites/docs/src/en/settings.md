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
| Extensions | Servers, remote servers, skills and paired devices |
| Local API | An OpenAI-compatible API on this computer, off by default |

![Draggy's general settings: language, and the switch that shows speed and memory while it answers.](shot:app-settings-general)

## Chat and Code

Each has **Preferences**: its model, thinking mode, web access and custom instructions. Chat adds **Talk** and **Library**. Code adds **Permissions** and **Projects**, where each project keeps its permission mode, its `AGENTS.md` or `DRAGGY.md` and everything you have always-allowed.

The Library page indexes a folder of documents by meaning, so searches in Chat find the relevant passages. Indexing needs an embedding model. Draggy uses the one you chose, or picks one sized to your graphics card and downloads it the first time you add a folder. When a different model takes over, the folders you added earlier are indexed again with it.

Custom instructions are added to every conversation on that side.

Code's Preferences also holds **Subagents** and **Subagent models**. [Subagents](doc:chat-and-code#subagents) explains both.

## Remote access

Open **Settings > Remote access**, click **Pair a device**, then scan the QR code or open the link on your phone. **Revoke all** cuts off every device.

Messages are end-to-end encrypted and the relay only sees ciphertext. Draggy uses `relay.draggy.org`, or a relay you host yourself, set under **Advanced**. Any paired device can answer a pending approval.

## The local API

On `127.0.0.1:11500`, loopback only, Bearer key required, and requests carrying an `Origin` header are refused outright so a web page cannot reach it. It serves `/v1/models` and `/v1/chat/completions`.
