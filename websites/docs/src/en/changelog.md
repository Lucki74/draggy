---
title: "Changelog"
description: "Where release notes live and how versions are numbered."
section: reference
---

Every build of Draggy is a release on GitHub, with its notes and installers: [Draggy releases](https://github.com/Lucki74/draggy/releases).

## Build 21

- Answers can hold drawings: pages, charts and 3D scenes appear right in the chat. See [Drawings and 3D scenes](doc:chat-and-code#drawings).
- **White** is a new light theme in `Settings → Appearance`.
- Settings are grouped by what they are about, and the search finds any setting.
- **Notify me when an answer is ready** in General sends a system notification when an answer is done or Draggy needs you.
- Voice mode speaks English with seven voices and has push to talk. Talk now also answers with models that always think first.
- Thinking and tool calls show as quiet lines, the model menu shows logos, and a long paste becomes a card in the message box.
- Subagents can run at the same time.
- Setup lets you choose the drive that stores models.
- The browser pane blocks ads on macOS and Linux.
- PDF exports on macOS have numbered A4 pages.
- Arabic and Hebrew answers run from right to left.
- Together AI is no longer offered for pictures, because it stops making them on January 4. OpenAI ends its voice on January 6, and Talk then uses a voice on your computer.

## Build 20

- **Smart approvals** in the Code settings let a small risk model on your computer run low-risk sandbox commands without asking. Anything it flags or cannot rate still asks. It is off until you turn it on and agree to download the model.
- Commands can run in Draggy's sandbox, in a Docker container or on an SSH host from `~/.ssh/config`. Long commands keep running in the background while the agent works, and files changed on an SSH host sync back with undo.
- After an edit, language servers on your `PATH` report errors to the agent, and **Report warnings** adds warnings too. **Language servers** in the Code settings lists the ones Draggy found.
- A **Side model** runs summaries, titles and quick subagents on a second engine beside the main model. Draggy places it on the GPU or the CPU where it fits, and says when there is no room.
- **New task in a worktree** gives a task its own git worktree and branch. When it ends, a card offers **Squash and merge**, **Fast-forward** or **Discard**.
- The **GitHub** extension takes a personal access token. With it the agent can also open pull requests and read review comments, issues and CI logs, and a pull request card has a **Fix CI** button.
- The repo map knows symbols and who calls them, and the agent can search code with it.
- **Documents** in a project's settings adds folders that only that project's chats search, with sources cited in answers. Embeddings run on Draggy's engine by default, or through an OpenAI-compatible API, and the index can live in Qdrant or Chroma.
- Remote access lets a phone or another computer chat with Draggy. Pair it with a QR code in `Settings → Remote access`. The relay passes only encrypted messages, and any paired device can answer an approval. The Telegram bot is gone.
- Recipes bundle a prompt, its skills, MCP servers and settings into a `.draggy-recipe` file. **Import recipe** and **Export recipe** are on the Routines page, a recipe can run as a routine, and `draggy acp --recipe` starts an editor session from one.
- On macOS and Linux the agent browser runs in Chrome for Testing, which setup offers to download. The browser pane has tabs, **Open in system browser**, and **Pause**, **Stop** and **Take over** while the agent drives it.
- **No limits** in the composer asks for answers without refusals. Cloud models get only the prompt, and a local model can use an unrestricted build from Hugging Face or one Draggy builds on your computer.
- **Export…** opens a dialog with a format and options for tool calls and thinking. **Import session** is at the top of the sidebar.
- A provider can hold several API keys. **Add another key** saves one, and **Use** picks which one runs.
- **Add to favorites** lists a model under **Favorites** in the model menu.
- A subagent card opens the subagent's conversation, and you can message it while it runs.
- `Settings → Updates` has a channel: Releases, or Main for dev builds.
- `Settings → Memory` turns memory on or off and decides whether Draggy saves notes on its own.
- `draggy acp` takes `--recipe`, `--recipe-value` and `--recipe-servers`.

## Build 19

- Commands the agent runs go to a sandbox that sees only the project folder, in every mode but YOLO. It has no network unless you turn on **Network in the sandbox**, and then reaches only the public internet, through a proxy Draggy runs on your computer.
- On Windows the sandbox is a WSL container. A new install sets up WSL, so Windows asks for administrator rights and may need a restart. After an update from build 18, the line above the message box offers **Set up WSL**.
- On Linux the sandbox is a small Debian virtual machine that needs `/dev/kvm`. Apple silicon Macs run the same virtual machine. On macOS, Draggy supports Apple silicon only.
- Where the sandbox can't start, a line above the message box says why and every command asks you first. YOLO runs commands directly on your computer.
- The `draggy` command line tool comes with Draggy. The Windows installer asks whether to add it, the .deb and .rpm packages put it in `/usr/bin`, and on macOS and with the AppImage, **Command line tool** in `Settings → General` adds it.
- Hooks run your own commands before and after tool calls. The agent can hand a task to a subagent with its own context, shown as a card you can stop.
- Routines run a saved prompt on a schedule. A Telegram bot can talk to Draggy, with approvals as buttons.
- **Compare models** sends one prompt to two, three or four models and shows the answers side by side.
- **Rewind** takes a chat and its files back to an earlier message. A session can be exported and any chat forked.
- Draggy can remember short notes about you and your projects, and you can edit them in the memory editor.
- `Settings → Extensions` has an **Import** tab that copies skills, instructions and MCP servers from Claude Code and Codex. Keys and tokens are never copied.
- **Scan** in `Settings → Providers` finds local servers such as Ollama, LM Studio and colibri on common ports.
- The local engine updates itself. With **Auto-update at startup** off in `Settings → Updates`, Draggy installs nothing at launch and shows a newer engine with an **Install** button.
- The Statistics tab shows how much of a ChatGPT or Claude plan you have used, even before your first chat.
- Long chats fold when a quarter of the model's window is left. Local models count it with the engine's own tokenizer.
- Text size is set in pixels, from 7 to 16, and sizes all text in the app.
- **Add files** takes videos. Answers can draw Mermaid diagrams.
- Pictures in answers from Wikimedia, Pexels, Pixabay and Flickr load right away. Others load after a click.

### Fixes

- The engine downloaded on first use comes from a llama.cpp release at least three days old, and a file without a published checksum is refused.
- Chats are saved in Draggy's database again, also while a reply streams, and deleted chats stay deleted.
- Replies cut off before the end no longer show as complete.
- Escape on an open image or on Settings no longer stops the agent. On a waiting question, it skips the question and the turn goes on.
- A message you queue during a reply waits for the whole reply, and a follow-up waits until its own project is on screen.
- Editing a file that is not UTF-8 text is refused instead of damaging the file. File tools can no longer change anything inside a .git folder.
- Stop works while a local model is still reading a long prompt. On macOS and Linux, the local model server no longer keeps running after Draggy quits or crashes.
- Claude models with thinking no longer fail on the second message or on **Regenerate**.
- MCP tools get list and object arguments as they were written, and tools with long names work.
- Cancelling Talk closes the microphone at once, and long replies in a cloud voice are no longer cut off.
- A page the agent opened in the browser pane can no longer send it to an address on your computer or your local network.
- On Windows, a command run as administrator stays in its folder and its output reads correctly, and Git Bash no longer leaves its PATH and TEMP behind for the next command.

## Build 18

- API keys save on every Mac and Linux system. A key file tied to the machine encrypts them, so no system keychain is needed.
- On macOS the window uses the system traffic lights, closing it keeps Draggy in the Dock, and MCP servers no longer add a second Dock icon.
- Chats export as PDF, and PDF export works on macOS.
- Settings has **Check for updates** and a **Default shell** for new terminals, which otherwise open your login shell.
- MCP servers install with the npm that ships with Draggy.
- `Settings → Code → Permissions` has **Always allow** and **Never allow** rules for a command, path, tool or website, in every project or just one. A Never allow rule holds in every mode, auto included.
- Any model can be deleted from `Settings → Models`, even the one in use. Each role falls back to a model that is left, and embedding models no longer show up as chat models.

### Fixes

- The browser pane's address bar and back and forward buttons work on macOS and Linux.
- Folders that are not Git repositories no longer fill the log with Git errors.

## Build 17

- Draggy runs on the same Tauri app on Windows, macOS and Linux.
- Draggy is available on macOS, for Apple silicon Macs on macOS 14 or newer. It is signed ad hoc, so right click it and pick **Open** the first time.
- Linux gets an AppImage next to the .deb and .rpm packages.
- Every system updates itself from its own signed feed. On Windows, build 16 can't update by itself: install build 17 by hand once.
- Video tools on macOS and Linux use a bundled ffmpeg.
- Models from an added provider have an on/off switch and start switched on.
- The context window is read from llama.cpp and vLLM model lists.

### Fixes

- Adding a Custom (OpenAI-compatible) provider works again.
- Free disk space is right on macOS.
- Chat stays visible when the side pane is dragged wide.
- Web searches no longer come back empty when a search engine shows a bot check.

## Build 16

- macOS builds were paused; this build shipped for Windows and Linux.
- Download errors say what to do about a full disk, a folder you can't write to, a bad checksum or a blocked address.
- Skills switched on past the 40th can still be used.

### Fixes

- Model downloads on Windows no longer fail with "URL refused by outbound security policy".
- Closing or crashing Draggy no longer leaves llama-server or shell processes running.
- MCP tools that only claim to be read-only ask before they run, and web fetches stop at 16 MiB.
- When several files change at once, every one is picked up, so open canvases no longer go stale.
- Enter with an input method editor, Escape in menus and rename, and retry on the crash screen work again.

## Build 15

### Fixes

- The AI can read attached videos again.

## Build 14

- Videos can be attached to a chat.
- The local API speaks the tool and message formats of Codex, Claude Code, Cline and Open WebUI.

### Fixes

- Replies in chats signed in with an account are no longer empty.
- Tool calls and follow-up messages in ChatGPT chats work.
- Browser tool calls show as completed instead of failed.

## Build 13

- Draggy starts in a small window that checks for an update, downloads it and restarts into the new version. **Start without updating** skips it.
- After an update, the startup window shows the new version.

### Fixes

- Every skill in the built-in library is installed.
- Long messages in non-Latin scripts are no longer treated as binary.

### Security

- Commands run as administrator no longer go through a hidden PowerShell window.

## Build 12

- Answers show generated or web-found pictures; click one to open the image viewer.
- Cloud image models from a connected provider appear in Settings next to local models.
- Cloud voice model and voice name can be picked in the Talk settings.
- Statistics price local replies at the OpenRouter rate of the model they are based on, with a cost by model breakdown.
- Steer notes can be taken back and edited.
- Research marks quotes not found on the page and lists sources per run.

### Fixes

- The cloud default model opens at startup.
- llama.cpp no longer reuses a stale context.
- Web search during research waits for the cooldown.
- The browser pane opens when the agent visits a page.
- The voice "Loading voice model" state is fixed.

### Security

- Private addresses found through DNS are blocked.
- More executable types are refused.
- Scripts and installers open in their folder instead of running.

## Build 11

Version 3.0.11, tagged `b-11` on GitHub.

- The Windows app runs on Tauri instead of Electron. Settings, chats and saved keys carry over, and the old install is removed after the upgrade.
- On Windows, agent commands run in a sandbox that sees the project folder and the toolchains on your PATH.
- npm, npx, vitest and other Node tools ask once, then run outside the sandbox, where they work.
- **Always allow here** covers a command prefix, so allowing `npm run` covers every script.
- The browser pane blocks more ads, scriptlet filters included, and its popped-out window has its own bar.
- Window controls are drawn in the app's title bar.

### Fixes

- Node commands no longer hang in the sandbox and get retried for dozens of steps.
- The administrator prompt for the sandbox appears once per computer, not at every launch.
- Sandboxed commands can list the folders above the project, so PowerShell and `dir` work there.

## Build 10

Version 3.0.10, tagged `b-10` on GitHub.

- Draggy updates itself on Windows, macOS and Linux. It checks at every launch, within a 4 second budget, and every 6 hours. It installs a found update in a small Updating Draggy window and relaunches. A late result installs on quit or from a dismissible restart notice. There is no Updates setting any more.
- macOS downloads the zip itself, checks its SHA-256 and swaps the app bundle after Draggy exits. If the folder is not writable, it opens the release page.
- Linux downloads and verifies the update in the background, then installs the .deb or .rpm with pkexec from the restart notice. Flatpak does nothing. Without pkexec, it opens the release page.
- Releases carry a SHA256SUMS.txt file.
- Every tool call shows live in chat: its name and arguments appear while the model is still writing them, and its steps stay with the chat when you reopen it.
- Read-only tool calls run in parallel.
- Deep research, Fact check, News brief and Trend scan read sources, keep them in a research library and cite them in the answer.
- Assistant turns are redesigned: the work of a turn folds into one summary. Diff panes, history and the git graph are reworked on every platform.
- Russian replaces Chinese as an interface language. The app's screens are in English, French, Spanish and Russian.
- AMD graphics cards use the ROCm build of llama.cpp automatically when it is published. There is no setting for it.

### Fixes

- Removed the Gemini account provider.

## Version numbers

A release has a build number and a version. Build 11 is version 3.0.11 and is tagged `b-11` on GitHub. A build made from source has version 3.0.0, which Draggy labels dev build. That version is never released.

From build 19 on, the Windows installer has the version in its name, as in `draggy_3.0.19_setup.exe`.

## Getting a new version

Draggy updates itself on Windows, macOS and Linux. [Installation](doc:installation#updates) has the details.
