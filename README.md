<div align="center">

<a href="https://draggy.org">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/media/mark-dark.svg"/>
    <img width="112" alt="The Draggy dragon" src=".github/media/mark-light.svg"/>
  </picture>
</a>

# Draggy

**A desktop app that runs AI models on your own computer and uses them as a coding agent.**

It also chats, searches the web, talks and draws images. Free, open source, no account.

<sub>Download for</sub>

[![Download for Windows](https://img.shields.io/badge/Windows-1e78b4?style=for-the-badge)](https://github.com/Lucki74/draggy/releases/latest) [![Download for macOS](https://img.shields.io/badge/macOS-1e78b4?style=for-the-badge)](https://github.com/Lucki74/draggy/releases/latest) [![Download for Linux](https://img.shields.io/badge/Linux-1e78b4?style=for-the-badge)](https://github.com/Lucki74/draggy/releases/latest)

[Website](https://draggy.org) · [Docs](https://docs.draggy.org) · [Quickstart](https://docs.draggy.org/quickstart) · [Releases](https://github.com/Lucki74/draggy/releases) · [Contributing](CONTRIBUTING.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="websites/www/assets/clips/code-dark.jpg"/>
  <img width="100%" alt="Code mode: Draggy edited two files in a project, ran the tests and says they pass" src="websites/www/assets/clips/code-light.jpg"/>
</picture>

<sub>Code mode with Qwen 3.5 9B, running on the same computer</sub>

</div>

## What it does

Open a project folder and ask for a change. The agent reads the code, edits files and runs commands, and every edit is a diff you can undo.

If you've used LM Studio, Jan or Ollama, the big difference is the coding agent. If you've used Claude Code or Codex, Draggy is the same kind of agent, built to run on local models.

- **Local models without setup.** Draggy suggests a GGUF model that fits your hardware, downloads it and runs it with `llama.cpp` on CUDA, Vulkan, Metal or the CPU.
- **Commands run in a sandbox.** In every mode but YOLO, they see only the project folder and have no network unless you turn it on.
- **You decide how much it may do.** Five permission modes go from Plan only, which changes nothing, to YOLO, which asks for nothing.
- **Cloud models are optional.** Use a ChatGPT or Claude plan you already pay for, an API key, or a server you run, such as Ollama or LM Studio.
- **No telemetry.** The [privacy page](https://docs.draggy.org/privacy) lists what Draggy sends and to whom.

## See it

<div align="center">

<img width="100%" alt="Draggy edits two files in a sample project, asks before running npm test, and reports the result" src=".github/media/demo-code.gif"/>

<sub>The agent changes a function and its test, then asks before it runs them. Model waits are sped up 6 times.</sub>

</div>

<table>
<tr>
<td width="50%" align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="websites/docs/assets/img/app-permission-modes-dark.webp"/>
  <img alt="The permission mode menu, with Accept edits chosen" src="websites/docs/assets/img/app-permission-modes-light.webp"/>
</picture>
<br/><b>Permission modes</b><br/><sub>Pick what the agent may do in each project</sub>
</td>
<td width="50%" align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="websites/www/assets/clips/research-dark.jpg"/>
  <img alt="A chat answer based on a web page, with a link to its source" src="websites/www/assets/clips/research-light.jpg"/>
</picture>
<br/><b>Web search</b><br/><sub>Answers link to the pages they came from</sub>
</td>
</tr>
<tr>
<td width="50%" align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="websites/www/assets/clips/image-dark.jpg"/>
  <img alt="A generated picture of a cat asleep on a windowsill" src="websites/www/assets/clips/image-light.jpg"/>
</picture>
<br/><b>Images</b><br/><sub>Drawn on your computer or by a cloud model</sub>
</td>
<td width="50%" align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="websites/docs/assets/img/app-skill-request-dark.webp"/>
  <img alt="The proofreader skill correcting a sentence in a chat" src="websites/docs/assets/img/app-skill-request-light.webp"/>
</picture>
<br/><b>Skills</b><br/><sub>Type a slash and a skill's name to run it</sub>
</td>
</tr>
</table>

## Features

**Coding agent**

- Git worktrees for separate tasks, merged back from a card
- GitHub pull requests, review comments, issues and CI logs, with a Fix CI button
- Subagents with their own context, which you can open and message while they run
- A repo map of symbols and callers, and language server errors after each edit
- Runs inside Zed and other editors through [`draggy acp`](https://docs.draggy.org/acp)

**Chat and research**

- Web search without an API key, and deep research with sources
- Your own document folders, searched per project with sources cited
- One prompt sent to up to four models, side by side
- A folder for every chat, where the model saves files and runs code
- Spoken conversations, with a local or cloud voice

**Extensions and automation**

- MCP servers and 572 built-in skills, plus import from Claude Code and Codex
- Routines that run a saved prompt on a schedule
- Remote access from a paired phone or computer, end-to-end encrypted
- A [local API](API.md) that speaks the OpenAI, Anthropic and Ollama formats

<details>
<summary><b>More features</b></summary>
<br/>

- Hooks that run your own commands before and after tool calls
- Smart approvals, where a small local model lets low-risk sandbox commands run without asking
- Commands in a Docker container or on an SSH host instead of the sandbox, with long ones in the background
- Recipes that bundle a prompt, skills, MCP servers and settings into one `.draggy-recipe` file
- Rewind to an earlier message, fork a chat, or move a whole session as a `.draggy-session` file
- A Memory page where you read and edit what the assistant remembers
- Documents written as Word, PowerPoint, Excel or PDF files
- Videos in chat, read frame by frame by a vision model
- A side model on a second engine for summaries, titles and quick subagents
- Several API keys per provider, and your own OpenAI-compatible endpoints
- Statistics for cost, speed and plan limits
- The interface in English, French, Spanish and Russian

</details>

## Install

Get the file for your system from the [latest release](https://github.com/Lucki74/draggy/releases/latest). On the first launch, Draggy suggests a model that fits your hardware and downloads it once you agree.

| System | File | First launch |
| --- | --- | --- |
| **Windows** 10 or 11, 64-bit | `_setup.exe` | If SmartScreen stops it, choose More info, then Run anyway |
| **macOS** 14 or newer, Apple silicon only | `-macos-universal.zip` | Allow it in System Settings, Privacy & Security, Open Anyway |
| **Linux** x86_64 with WebKitGTK 4.1 | `.deb`, `.rpm` or `.AppImage` | Run `chmod +x` on the AppImage first |

The builds aren't signed with a developer certificate yet, which is why Windows and macOS warn you. You can check a download against `SHA256SUMS.txt` in the same release. Memory needs and every step are in [Installation](https://docs.draggy.org/installation).

<details>
<summary><b>How the sandbox works on each system</b></summary>
<br/>

In every permission mode but YOLO, the agent's commands go to a sandbox that sees only the project folder. If you turn on Network in the sandbox, they reach only the public internet, through a proxy Draggy runs on your computer.

- **Windows:** a WSL container. A new install sets up WSL, so Windows asks for administrator rights and may need a restart.
- **Linux:** a small Debian virtual machine. It needs `/dev/kvm`, open to your user.
- **macOS:** the same kind of virtual machine.

Under Pre-loaded tools you pick Minimal, Standard or Full. Full adds LibreOffice for Office files, for example. Where the sandbox can't start, a line above the message box says why, and every command asks you first. YOLO reaches the whole computer. [Permissions](https://docs.draggy.org/permissions#sandbox) has the details.

</details>

<details>
<summary><b>Draggy in Zed and other editors</b></summary>
<br/>

Editors that speak the Agent Client Protocol start the `draggy` program with `draggy acp`. The Linux `.deb` and `.rpm` install it. On macOS and with the AppImage, you add it under Command line tool in Settings, General. On Windows, or without the app, take the `draggy-acp` archive for your system from the [latest release](https://github.com/Lucki74/draggy/releases/latest). [Editors (ACP)](https://docs.draggy.org/acp) has the Zed settings.

</details>

<details>
<summary><b>Image models and very large models</b></summary>
<br/>

You download image models in Settings, Models. Stable Diffusion 1.5 needs about 2.5 GB of video memory and Z-Image Turbo about 6.5 GB. You can also pick a cloud image model from a provider you connected.

Mixture-of-experts models too large for memory can run on colibri, a separate local server. Start it, then press Scan in Settings, Providers. It reads parts of the model from the drive as it goes, so it is slow.

</details>

<details>
<summary><b>Updates and logs</b></summary>
<br/>

Draggy checks for updates at launch and every six hours. In Settings, Updates you can stop it from installing them at launch, or switch to dev builds from `main`.

Logs stay in Draggy's data folder, with prompts and other text hashed. [Troubleshooting](https://docs.draggy.org/troubleshooting) says where to find them.

</details>

## Build from source

You need Node 24, the Rust toolchain, CMake and a C++ compiler. [CONTRIBUTING.md](CONTRIBUTING.md#getting-it-running) lists the system libraries and the pinned `node` program to download before the first run.

```bash
cd app
npm install
npm run tauri:dev
```

That opens the app with hot reload. The code is laid out in [Building and architecture](https://docs.draggy.org/development).

## Contributing

Bug fixes and translation fixes can go straight to a pull request. For a new feature, open an issue first. Run `npm run check` from `app/` before you send it.

- [CONTRIBUTING.md](CONTRIBUTING.md) covers the setup and the rules, [MAINTAINERS.md](MAINTAINERS.md) says who reviews, and [RELEASING.md](RELEASING.md) explains how builds get out.
- Report bugs, and problems with the website or the docs, on the [new issue page](https://github.com/Lucki74/draggy/issues/new/choose).
- Report security problems through [SECURITY.md](SECURITY.md).
- To support Draggy, star the repo or see [DONATE.md](DONATE.md).

<div align="center">

<a href="https://github.com/Lucki74/draggy/graphs/contributors"><img alt="Draggy contributors" src="https://contrib.rocks/image?repo=Lucki74/draggy"/></a>

<a href="https://star-history.com/#Lucki74/draggy&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Lucki74/draggy&type=Date&theme=dark"/>
    <img width="70%" alt="Star history of Draggy" src="https://api.star-history.com/svg?repos=Lucki74/draggy&type=Date"/>
  </picture>
</a>

</div>

## License

Draggy uses the [Apache License 2.0](LICENSE). You can use it, change it, share it and ship it, commercial projects included, as long as you keep the [NOTICE](NOTICE) file. The license covers the code, not the Draggy name and logo. Provider logos in the app belong to their owners.

## AI Disclaimer

This app was coded almost entirely with the use of powerful AI models (Claude 5/Gemini 4), as well as it's documentation. 
Even if this is the case, beware not to say that it is "ai slop".

[AI slop](https://en.wikipedia.org/wiki/AI_slop): An internet slang term referring to digital content made with generative artificial intelligence that is perceived as lacking in effort, quality or meaning, and usually produced in high volume to gain advantage, to earn money, or to deceive people.

Draggy does not correspond to these criterias, and is really cool since an equivalent of Claude code but optimized for local models is not very common!
Anyways, if you did not notice, i wrote this myself (human).
