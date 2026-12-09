<div align="center">

<img width="96" height="96" alt="Draggy" src="websites/www/assets/img/draggy-icon-128.png"/>

# Draggy

A local AI assistant and coding agent for Windows, macOS and Linux. Free, open source, no account.

[![Website](https://img.shields.io/badge/Website-draggy.org-2b2b2b?style=flat&logo=vercel&logoColor=white)](https://draggy.org)
[![Download](https://img.shields.io/badge/Download-installers-2b2b2b?style=flat&logo=github&logoColor=white)](https://github.com/Lucki74/draggy/releases)
[![Release](https://img.shields.io/github/v/release/Lucki74/draggy?style=flat&label=release&color=2b2b2b)](https://github.com/Lucki74/draggy/releases/latest)
[![License](https://img.shields.io/github/license/Lucki74/draggy?style=flat&label=license&color=2b2b2b)](LICENSE)

<img width="880" alt="Draggy in Code mode, working on a sample project" src=".github/media/demo-code.gif"/>

<sub>Code mode on a sample project. Model waits are sped up 6 times.</sub>

</div>

Draggy is a desktop app that chats, browses the web and works in your project folders. Despite the name, it isn't slow. The core is written in Rust.

There is no account to make and no telemetry. What Draggy sends, and to whom, is on the [privacy page](https://docs.draggy.org/privacy).

Models run on your computer through an embedded `llama.cpp` engine, with GGUF weights from Hugging Face. You can also add a cloud provider with an API key, sign in with a ChatGPT or Claude plan you already pay for, or use a local server you already run, such as Ollama or LM Studio. The full list is in [Providers](https://docs.draggy.org/providers).

Packaged builds check for updates at launch and every six hours. Settings, Updates has a switch to stop installing at launch. It's the same Tauri 2 app on all three systems.

If you've used LM Studio, Jan or Ollama, the big difference is the coding agent. It reads, edits and runs commands in a project folder, and works under one of five permission modes. In every mode but YOLO, its commands run in a sandbox. It can also use colibri, which runs big Mixture-of-Experts models that don't fit in memory straight from your drive.

The full docs are at [docs.draggy.org](https://docs.draggy.org), in English, French, Spanish and Russian. Start with [Installation](https://docs.draggy.org/installation), or [Building and architecture](https://docs.draggy.org/development) if you want to work on the code.

## What it can do

- Local GGUF models via llama.cpp
- GPU acceleration with CUDA, Metal, Vulkan or ROCm
- A coding agent with undoable diffs
- A sandbox for the agent's commands on Windows, macOS and Linux
- Subagents with their own context
- Hooks that run your own commands before and after tool calls
- Rewind to an earlier message, fork a chat or export a session
- A folder for every chat, where the model saves files and runs code
- Separate chat and code workspaces
- Deep research
- Document generation
- MCP servers and 572 built-in skills
- Skills, instructions and MCP servers imported from Claude Code and Codex
- Routines that run a saved prompt on a schedule
- A Telegram bot, with approvals as buttons
- One prompt sent to two, three or four models, side by side
- Large MoE models from disk, through colibri
- Voice chat, with a local or cloud voice
- Image generation, local or through a cloud provider
- Pictures in answers, opened in a viewer
- Videos in chat, read frame by frame by a vision model
- A local API that speaks OpenAI, Anthropic and Ollama (see [API.md](API.md))
- External runtimes, cloud APIs, and ChatGPT or Claude plans
- Statistics for cost, speed and plan limits, with local turns priced at OpenRouter rates

## The sandbox

In every permission mode but YOLO, the commands the agent runs go to a sandbox that sees only the project folder. The sandbox has no network unless you turn on Network in the sandbox in Code's settings. Even then, commands reach only the public internet, through a proxy Draggy runs on your computer.

- Windows: a WSL container. A new install sets up WSL, so Windows asks for administrator rights and may need a restart.
- Linux: a small Debian virtual machine. It needs `/dev/kvm`, open to your user.
- macOS: the same Debian virtual machine, on Apple silicon.

Draggy downloads the sandbox's disk once and checks it against a hash built into Draggy. Where the sandbox can't start, a line above the message box says why, and every command asks you first. YOLO has no sandbox and reaches the whole computer. The details are in [Permissions](https://docs.draggy.org/permissions#sandbox).

## Installing

You can get installers for Windows (`.exe`), macOS (`.zip`, Apple silicon only) and Linux (`.deb`, `.rpm`, AppImage) from [draggy.org](https://draggy.org) or the [Releases page](https://github.com/Lucki74/draggy/releases/latest). The first time you open it, Draggy suggests a model that fits your hardware and downloads it for you. System requirements and setup per platform are in [Installation](https://docs.draggy.org/installation).

Draggy also comes with the `draggy` command line tool. The Windows installer asks whether to add it, the `.deb` and `.rpm` put it in `/usr/bin`, and on macOS and with the AppImage, Settings, General has a Command line tool row that adds it. How to use it is in [Command line](https://docs.draggy.org/cli).

Image generation is optional. You install it from Settings, under Models. The engine is its own download, 17 to 900 MB depending on the build. Stable Diffusion 1.5 needs about 2.5 GB of video memory and Z-Image Turbo about 6.5 GB. With less, the weights stay in system memory. You can also pick a cloud image model from a provider you connected, and that one needs no engine at all.

colibri is a local server for large models. Start it, then press Scan in Settings, under Providers, and Draggy lists its models. It reads parts of the model from the drive as it goes, so it is slow.

If Draggy is useful to you, starring the repo helps other people find it.

## Building from source

[![Build](https://img.shields.io/github/actions/workflow/status/Lucki74/draggy/ci.yml?style=flat&label=build&logo=githubactions&logoColor=white)](https://github.com/Lucki74/draggy/actions/workflows/ci.yml)

![Tauri](https://img.shields.io/badge/Tauri-24C8DB?style=flat&logo=tauri&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-000000?style=flat&logo=rust&logoColor=white)
![React](https://img.shields.io/badge/React-20232A?style=flat&logo=react&logoColor=61DAFB)
![TypeScript](https://img.shields.io/badge/TypeScript-3178C6?style=flat&logo=typescript&logoColor=white)
![Vite](https://img.shields.io/badge/Vite-646CFF?style=flat&logo=vite&logoColor=white)
![Tailwind CSS](https://img.shields.io/badge/Tailwind-06B6D4?style=flat&logo=tailwindcss&logoColor=white)
![SQLite](https://img.shields.io/badge/SQLite-003B57?style=flat&logo=sqlite&logoColor=white)

[![M8ven Score](https://m8ven.ai/badge/mcp/lucki74-draggy-1jbywd?v=cb3b9216ec8930f61be77210c1f8a9ce)](https://m8ven.ai/mcp/lucki74-draggy-1jbywd?s=readme)

On Windows, macOS or Linux, with Node 24:

```bash
cd app
npm install
npm run tauri:dev
```

That starts Vite and the Tauri window with hot reload. The first run needs the Rust toolchain, the system libraries for your platform and the pinned `node` sidecar, see [CONTRIBUTING.md](CONTRIBUTING.md). Before you open a pull request, `npm run check` runs the typecheck, the linter and the tests.

The repo layout is in [Building and architecture](https://docs.draggy.org/development). If you want to help, read [CONTRIBUTING.md](CONTRIBUTING.md) first. [MAINTAINERS.md](MAINTAINERS.md) lists who reviews and merges changes, and how to become one of them. [RELEASING.md](RELEASING.md) explains how builds get out. Security problems go through [SECURITY.md](SECURITY.md), not a public issue.

## Logs

Draggy writes normal events to `app.log` in its data folder and detailed traces to `debug.log`. Prompts and other text are hashed in both, so your chats don't end up in a log. Where to find them on each system is in [Troubleshooting](https://docs.draggy.org/troubleshooting).

## Rough edges

- Answers are only as good as the model you pick, its size and its quantization.
- Speed depends on how much CPU and GPU memory bandwidth you have.
- Large models depend on your drive. A hard disk or a USB drive is usually too slow to be useful.
- Background tasks don't run in the sandbox yet.

## Websites

- [websites/www](websites/www): the source of [draggy.org](https://draggy.org)
- [websites/docs](websites/docs): the source of [docs.draggy.org](https://docs.draggy.org)

Report a problem with the website or the docs with the Website or Documentation form on the [new issue page](https://github.com/Lucki74/draggy/issues/new/choose).

## License

Draggy uses the [Apache License 2.0](LICENSE). You can use it, change it, share it and ship it, commercial projects included, as long as you keep the [NOTICE](NOTICE) file.

### Trademarks

The license covers the code, not the Draggy name and logo. Provider logos in the app belong to their owners.

## AI Disclaimer

This app was coded almost entirely with the use of powerful AI models (Claude 5.5/Gemini 4), as well as it's documentation. 
Even if this is the case, beware not to say that it is "ai slop".

[AI slop](https://en.wikipedia.org/wiki/AI_slop): An internet slang term referring to digital content made with generative artificial intelligence that is perceived as lacking in effort, quality or meaning, and usually produced in high volume to gain advantage, to earn money, or to deceive people.

Draggy does not correspond to these criterias, and is really cool since an equivalent of Claude code but optimized for local models is not very common!
Anyways, if you did not notice, i wrote this myself (human).
