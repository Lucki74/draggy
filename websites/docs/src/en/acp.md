---
title: "Editors (ACP)"
description: "Running Draggy's agent inside Zed or another editor with draggy acp: install, connecting a model, flags, permission modes, the sandbox and the tools."
section: reference
---

`draggy acp` serves Draggy's coding agent to an editor such as Zed over the [Agent Client Protocol](https://agentclientprotocol.com) (ACP). The editor starts `draggy acp`, sends it JSON-RPC 2.0 messages on stdin and reads the replies on stdout. Draggy speaks version 1 of ACP, so an editor that only speaks a later version will not connect.

The editor sends the prompts and the project folder of each session, and shows Draggy's permission questions. `draggy acp` takes no prompt of its own.

- `draggy acp --setup` chooses how to reach a model and saves it, then exits.
- `draggy --help` lists the flags and the tools.
- `draggy --version` prints the build number, as `draggy build N`.

## Install

> [!PLATFORMS]
> - Windows: Download `draggy-acp-windows-x86_64.zip` from the [Releases page](https://github.com/Lucki74/draggy/releases/latest) and unpack `draggy.exe` into a folder on your `Path`, or point your editor at its full path. It is linked with a static C runtime, so it needs no Visual C++ runtime. The Draggy installer does not install `draggy.exe` and does not change your `Path`; an update removes the copy an earlier build put in the `bin` folder.
> - macOS: Download `draggy-acp-darwin-aarch64.tar.gz` from the [Releases page](https://github.com/Lucki74/draggy/releases/latest). It holds one `draggy` program for Apple silicon, signed ad hoc. If Draggy is installed, you can press Install next to Command line tool in `Settings → General` instead. macOS asks for your password, then `/usr/local/bin/draggy` links to the tool inside Draggy.app.
> - Linux: The .deb and .rpm install `/usr/bin/draggy`. With the AppImage, press Install next to Command line tool in `Settings → General`, which links `~/.local/bin/draggy` to the AppImage and says when `~/.local/bin` is not on your `PATH`. On other systems, download `draggy-acp-linux-x86_64.tar.gz` from the [Releases page](https://github.com/Lucki74/draggy/releases/latest).

Each archive holds the one `draggy` program. `SHA256SUMS.txt` on the same release lists the SHA-256 of every file, so you can check the download before you run it.

## Using Draggy in Zed

Add Draggy as a custom agent in Zed's `settings.json`, then pick it from the new-thread menu of the agent panel:

```json
{
  "agent_servers": {
    "Draggy": {
      "type": "custom",
      "command": "draggy",
      "args": ["acp"]
    }
  }
}
```

With no flags, Draggy uses what `draggy acp --setup` saved, or the running Draggy app (see below). To name a provider and a model, add them to `args`:

```json
{
  "agent_servers": {
    "Draggy": {
      "type": "custom",
      "command": "draggy",
      "args": ["acp", "-p", "openai", "-m", "gpt-4.1"],
      "env": { "OPENAI_API_KEY": "sk-..." }
    }
  }
}
```

When the editor says it can run a setup in a terminal, Draggy offers one sign-in method, `draggy-setup`. If no model can be reached yet, the session answers with the ACP error `AUTH_REQUIRED` (`-32000`), and the editor can run `draggy acp --setup` in a terminal with the same flags, then try again.

## Connecting to a model

`draggy acp --setup` asks one question at a time in the terminal: use the Draggy app, or a provider. For a provider it asks which one, its address when it has none, its API key and the model. It saves the choice in `acp.json` in Draggy's data folder, and the key, encrypted, in the app's keystore (`secrets.bin`), so the app and `draggy acp` share it. It never shows the key.

Each session picks its model in this order:

1. `--provider` and `--model` on the command line. The model can also come from `DRAGGY_MODEL`.
2. The provider and model in `acp.json`.
3. The local API of the running Draggy app.

`--provider` takes a provider from Draggy's catalog, such as `openai` or `anthropic`, or one you added in the app. `--provider app` asks for the running app by name. Draggy talks to providers with an API key or a local server. Providers you sign in to with a plan, such as ChatGPT or Claude, are refused here.

The API key comes from the first of these that has one:

1. `DRAGGY_API_KEY`.
2. The provider's own variable, `<PROVIDER>_API_KEY`, such as `OPENAI_API_KEY`.
3. The keys saved in the Draggy app or by `draggy acp --setup`.

A local server such as Ollama needs no key.

To use the app's models, turn on **Serve an OpenAI-compatible API on this computer** in `Settings → API`. Draggy then talks to `http://127.0.0.1:11500/v1`, or the port you set there, with the key the app saved. Without `--model` it uses the app's **Default model**, else a local model the app lists. With **List cloud models** on, the app also lists the models of the providers you connected there, ChatGPT and Claude plans included, and `draggy acp` can use them through the app.

## Flags

| Flag | What it does | Default |
| --- | --- | --- |
| `-p`, `--provider <id>` | A catalog provider, one added in the app, or `app` | `acp.json`, else the running app |
| `-m`, `--model <id>` | Model id, or set `DRAGGY_MODEL` | `acp.json`, else the app's |
| `--base-url <url>` | The provider's address, needed for `custom`. Needs `--provider` | the provider's |
| `--tools <list>` | `all`, `none`, or built-in tool names joined by commas | `all` |
| `--mode <mode>` | `plan`, `ask`, `accept-edits`, `turbo` or `yolo` | `ask` |
| `--network` | Let commands in the sandbox VM reach the public internet through a proxy | off |
| `--max-turns <n>` | Most model requests in one prompt | |
| `--system <text>` | Extra instructions, added to Draggy's own | |
| `--recipe <file>` | Start from a `.draggy-recipe` file: its prompt, mode and MCP servers | |
| `--recipe-value <name=value>` | A value for the recipe's prompt, once per value | |
| `--recipe-servers` | Also start the recipe's MCP servers, with the variables they name taken from this shell | |
| `--max-tokens <n>` | Limit each answer's length | |
| `--temperature <x>` | Sampling temperature, 0 to 2 | |
| `--timeout <secs>` | Stop each prompt after this long. The time a permission question waits for your answer does not count | 600 |
| `--setup` | Choose the Draggy app or a provider, save its API key, and exit | |
| `-h`, `--help` | Show the help | |
| `-V`, `--version` | Show the build number | |

`--tools` filters only Draggy's own tools. The tools of the editor's MCP servers are always offered.

## Permission modes

The modes match the app's [permissions](doc:permissions), with two differences: `yolo` still uses the sandbox, and `accept-edits` takes the place of Smart, because `draggy acp` has no risk model. The editor can switch between them during a session (`session/set_mode`).

- `plan` reads the project and changes nothing.
- `ask` asks before every edit and every command. This is the default.
- `accept-edits` edits without asking, and asks before commands.
- `turbo` edits the project and runs commands in the sandbox without asking. It asks before anything outside them.
- `yolo` asks for nothing.

A question offers **Allow once** and **Reject**. For a file inside the project folder it also offers **Always allow this path in this session**. The **Never allow** rules you saved in the app for every project hold here too.

Your [hooks](doc:permissions) run here as well: the ones you added in the app, and the ones in the project's `.draggy/hooks.json` while it is the text you trusted in the app. Draggy skips a file you have not trusted and says so.

> [!IMPORTANT]
> In every mode, `yolo` included, commands run in the sandbox VM when it is set up. Without the sandbox, every command asks you first, one by one, in every mode but `plan`.

## The command sandbox

`draggy acp` uses the same sandbox as the app, in the same data folder. Set it up once in the Draggy app; `draggy acp` does not download it. It boots the tier you chose in the app (Minimal, Standard or Full) and tells the model which tools it holds. Draggy's documentation is mounted read only inside it.

- Linux and Apple silicon Macs: commands run in a Debian VM that sees only the project folder. Draggy finds the `draggy-sandbox` launcher next to `draggy`, in the app it ships with, or in an installed Draggy app, or where `DRAGGY_SANDBOX_LAUNCHER` points. On Linux, libkrun comes from the `krun` folder beside the launcher, or from the folder `DRAGGY_KRUN_LIB_DIR` names. Until the sandbox is ready, commands run on your computer, as you, after you allow each one.
- Windows: commands run in a WSL container that sees only the project folder. Until it is set up, `run_command` is left out, because `draggy acp` has no shell of its own on Windows.

When commands run elsewhere than the sandbox, Draggy says why at the start of the session.

Commands in the VM have no network unless you pass `--network`. With it, they reach the public internet only through a proxy that Draggy runs on your computer, on ports 80 and 443 only. With `--network` and no sandbox ready, the session does not start.

`DRAGGY_API_KEY` and the provider's key variable are never handed to commands or MCP servers on your computer. If a command in the VM creates a git repository, or changes the config, hooks or attributes of one, Draggy names its path in a notice and leaves it in place, since an editor or a terminal that runs git there could run what is in it.

## Built-in tools

| Group | Tools |
| --- | --- |
| Files and documents | `read_file`, `write_file`, `edit_file`, `create_file` |
| Commands | `run_command`, and on your computer only, the background tasks `task_output`, `task_list`, `task_stop`, `task_wait` and `task_input` |
| Git, read only | `git_status`, `git_diff` |
| Web | `search_web`, `read_url` |
| Plan | `update_plan` |
| Skills | `use_skill`, when you have skills installed |
| Video | `video_info`, `video_view`, `video_frame`, when `ffmpeg` and `ffprobe` are next to `draggy` or on your `PATH` |

When the editor says it can read and write files (`fs.readTextFile` and `fs.writeTextFile`), the file tools go through the editor, so they see unsaved changes and the editor saves the result. Otherwise they work on the disk.

`search_web` needs no search API key. Like the app's **Automatic** web search, it asks several search engines a few at a time until one wave finds results.

Memory, the interactive browser and image generation are the app's alone, and `draggy acp` does not offer them.

## Sessions and prompts

- The editor's model menu lists the chosen model and the others Draggy knows for that provider. A model you pick (`session/set_model`) applies from the next prompt.
- After each prompt Draggy saves the session in the `acp-sessions` folder of its data folder, a database apart from the app's chats. The editor can open it again later (`session/load`), with its conversation, its tool calls and its mode.
- Images go to the model with the prompt: PNG, JPEG, WebP and GIF, up to 20 MiB each and 10 per prompt.
- Up to 64 files mentioned with `@` go along too. A text file longer than 256 KiB is cut, and the model is told to read the rest.
- Stopping the reply in the editor (`session/cancel`) cancels the turn, including a permission question that is still open.

## Editor MCP servers and terminals

MCP servers the editor passes with a session start with it and stop when Draggy exits, and their tools join Draggy's own.

- Local servers (`stdio`) run as programs in the project folder, without the API key variables.
- Remote servers over streamable `http` get the headers the editor gives.
- Draggy does not take a server's word that a tool only reads, so such a call is treated like one that changes things.
- Servers that use `sse` are skipped, and Draggy says which ones did not start.

When the editor offers terminals (`clientCapabilities.terminal`), a command that runs on your computer, outside the VM, runs in one of the editor's terminals once you allow it, so you can watch it there. Its output is kept to 128 KiB. Commands in the sandbox VM stay in the VM, and their output comes back as text.

## Not supported yet

- Audio in prompts.
- MCP servers over SSE.
- Signing in to ChatGPT or Claude directly. Use them through the running Draggy app instead.
