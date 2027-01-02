---
title: "Permissions"
description: "Five modes, from only proposing to working on its own."
section: control
---

Every tool call goes through one check before it runs, built-in tools and extension tools alike.

| Mode | Reads | Edits | Deletes | Commands |
| --- | --- | --- | --- | --- |
| Plan only | Yes | No | No | No |
| Ask first | Yes | Asks | Asks | Read-only ones run, others ask |
| Smart | Yes | Yes | Asks | Read-only and low-risk ones run, others ask |
| Turbo | Yes | Yes, in the project | Yes, in the project | In the sandbox |
| [YOLO](doc:glossary#auto) | Yes | Yes | Yes | Yes |

![The permission mode menu open in a project, listing Plan only, Ask first, Smart, Turbo and YOLO, with Smart chosen.](shot:app-permission-modes)

> [!WARNING]
> **YOLO** has no sandbox and reaches the whole computer. Use it for machines you can restore.

**Smart** is the default. Every edit shows as a diff and can be undone. Chat, which has no project folder, runs in **Turbo** without prompts, so its commands stay in the sandbox and ask first where there is none. In Code, `Settings → Permissions → New projects start in` sets the mode a new project begins with.

In the browser pane the agent clicks and types on any site without asking, in every mode but **Plan only**. Draggy still asks before the agent:

- presses a button that looks like it pays, sends, posts, deletes or changes who may do what
- sends a form with Enter, and in some cases with its button. A plain search needs no question
- presses something Draggy cannot read, such as a button without a name

You can answer **Allow once**, **Allow for this session** or **Deny**. No answer within two minutes counts as no. Passwords, card numbers and one-time codes are yours to type. Draggy can miss such a button or field, so watch the agent on sites where you are signed in.

## The sandbox {#sandbox}

On Windows, commands run in a container in WSL, in every mode but **YOLO**. It works like the Linux VM below: it sees only the project folder, which is writable in every mode, and the project's `.git` folder is read only there. It has no network unless you turn on **Network in the sandbox**, and then reaches the internet only through Draggy's proxy. Anything outside the project folder needs your yes first, and the model has to ask for it. **YOLO** has no sandbox and covers the whole computer. It asks you to confirm once when you switch to it, and a command can ask for admin rights, which brings up the Windows prompt.

The Draggy installer sets up WSL on a new install. Windows asks for administrator rights and may need a restart. An automatic update does not set it up: in that case the line above the message box offers **Set up WSL**, which runs the same step after you agree. Once WSL works, Draggy downloads the sandbox image, about 470 MB for Standard, and checks it against the hash built into Draggy. Until then, or where WSL cannot start, a line above the message box says why and every command asks you first.

On Linux and on Apple silicon Macs, commands run in a Debian virtual machine that sees only the project folder, in every mode but **YOLO**. Each project gets one VM, which starts when you open a chat that can run commands, stops after five idle minutes and starts from a clean disk each time, so only changes in the project folder last. The project folder is writable in every mode. The VM has no network unless you turn on **Network in the sandbox** on the Sandbox page of Settings. Then commands reach the public internet only through a proxy that Draggy runs on your computer: only tools that use the `HTTP_PROXY` and `HTTPS_PROXY` variables get out, and nothing on your local network or on this computer can be reached. The proxy connects only to ports 80 and 443, so a git remote over SSH does not work; use its https address. If a command in the VM creates a git repository, or changes the config, hooks or attributes of one, a line above the message box names its path. Draggy leaves it in place: an editor or a terminal that runs git there could run what is in it. When the VM created the repository, Draggy's own git stays off for that project until you remove it. The first time, Draggy asks before downloading the Debian disk, about 470 MB for Standard, and checks it against the hash built into Draggy. On a Mac the download also holds the kernel the VM starts, about 490 MB in all. Until then, or where the VM cannot start (without /dev/kvm, for example), a line above the message box says why and every command asks you first. Background tasks run in the sandbox too.

**Pre-loaded tools**, in setup and on the Sandbox page of Settings, picks what the sandbox comes with. A new sandbox gets **Standard**, and one set up before Standard was published stays on **Minimal** until you change it.

| Choice | Tools | Download |
| --- | --- | --- |
| Minimal | Git, build tools, Python, Node.js and npm | About 190 MB |
| Standard | Minimal plus pandoc, ffmpeg, ImageMagick, text recognition, SQLite and Python libraries for data, charts and documents | About 470 MB |
| Full | Standard plus LibreOffice, Graphviz and more fonts | About 590 MB |

The **Sandbox** page of Settings, for Chat and Code alike, shows whether the sandbox is ready and why not, sets it up or tries again, and changes its tools. It also shows the disk space the sandbox takes: **Remove sandbox** deletes it and leaves your chats and project files. **Run commands in**, on the same page, picks where commands run: **Draggy's sandbox**, **Docker** or an **SSH host**. Docker downloads the image you name once, after you agree, then runs each command in a container with the project folder mounted. An SSH host comes from `~/.ssh/config`; files changed there sync back to the project, and each change can be undone. When a command removes most of the project there, Draggy keeps the files on this computer and says so in the command's output. When the choice cannot run a command, it runs in Draggy's own sandbox instead.

On macOS, Draggy supports Apple silicon only. Macs with an Intel processor are not supported. On one, commands run directly on your computer and each asks you first, except in **YOLO**.

Hooks are not sandboxed. The ones you add in **Settings > Hooks**, and the ones in a project's `.draggy/hooks.json` once you trust that file, run on this computer with your rights in every mode, on Windows, macOS and Linux. Trust is tied to the exact text of the file, but a hook can run a script in the project, and that script can change later.

A PreToolUse hook that gives no answer stops the tool call it checks, in every mode. The model is told why each time, and the chat shows the cause and where to fix or turn off the hook once per chat. These block:

- The hook cannot start: its shell is not installed, the shell cannot find or run its command, or the project folder is missing. A hook script whose own command is not installed counts too, because the shell reports both cases the same way.
- The hook runs past its timeout, 60 seconds unless you set another, at most 600.
- The hook's own process is stopped before it finishes. When a program the hook started is stopped instead, the hook ends with an exit code and counts as a failed hook. Stopping the chat yourself does not count. On Windows a stopped hook ends with an exit code, so there it counts as a failed hook.
- In a project whose hooks you trusted, `.draggy/hooks.json` is no longer a JSON object, or its `hooks` value is not an object. Every tool call in that project stops until you fix the file in an editor or remove it.

These do not block:

- A hook that exits with a code other than 0 and 2. The tool call goes ahead and the chat names the hook and the error.
- Stop, PostToolUse and SessionStart hooks. They only show the notice.

## Reading never asks

In any mode, plan mode included: reading and listing files, searching them, git status and diffs, web search, your document library, loading a skill, writing the plan. In **Ask first** and **Smart**, a git command that prints file contents, such as `git diff`, asks once a Never allow rule for a path holds in the project, because it could show the blocked file.

## The card

![A project in Smart, with a card asking for approval to run npm test and the buttons to answer it.](shot:app-settings-code)

| Button | Covers |
| --- | --- |
| Allow once | This call. The next one asks again. |
| Allow for this task | This kind of call for the rest of the reply. |
| Always allow here | Remembered for this project. For a command it covers the prefix, so allowing `npm run` covers every script. |
| Don't | Refused. The model carries on without it. |

When no sandbox is ready, macOS included, a command that would run on your computer asks you each time, in every mode but **YOLO**. The card then offers only **Run once on this computer** and **Don't**: an earlier **Always allow here** and an Always allow rule do not cover it, and a Never allow rule still blocks it. Where the sandbox is not set up, the card also offers **Set up the sandbox**, or **Set up WSL** on Windows without WSL, and the command then runs in the sandbox. While a setup runs, the line above the message box says so and commands wait for it. If it fails, that line shows the error and **Try again**.

`Settings → Permissions` lists everything you have allowed, each with **Remove**.

## Smart {#smart}

**Smart** edits project files without asking and asks before deletes. Commands that only read run on their own. A small risk model on this computer rates every other command, and one it rates low runs in the sandbox without asking. A command it flags or cannot rate asks first. So does every command on a fixed list, such as deleting outside the project, installing packages or sending data to a site. A Never allow rule still blocks.

The model is a separate download. Until it is there, **Smart** asks before every command that does more than read. Pick **Smart** in the menu to get it. Draggy asks before it downloads the model and ONNX Runtime. Both run on this computer only, and every project in **Smart** uses them. `Settings → Permissions → Remove the risk model` deletes both. Where no sandbox is ready, **Smart** asks before every command and offers no download.

**Smart** replaced the mode **Accept edits**, and projects and routines moved over. If the risk model was already downloaded while Smart approvals were off, they moved to **Ask first**.

`Settings → Permissions` holds rules that apply in every mode. Pick **Always allow** or **Never allow**, a kind (command, path, tool or website), the rule itself and where it holds: all projects or one. A Never allow rule wins over every mode and every Always allow, so a blocked command stays blocked even in **YOLO**. A blocked path also stops a command that names the file, one with a wildcard that fits it, and one that deletes or moves the folder it is in. For a rule with a wildcard, Draggy does not look inside folders of installed packages and builds, such as `node_modules`, `.venv` and `target`, before one is deleted. In a path, `*` and `?` stand for parts of a name: `*.pem` covers such files in every folder of the project, `src/*.pem` only those in `src`. A name without a wildcard, such as `.env`, covers the one in the project folder, and `**/.env` covers it in every folder. An Always allow path does not cover a link that leads out of it. A task that works in its own worktree follows the rules of the project it was started from, and [`draggy acp`](doc:acp) follows only the Never allow rules for all projects. A command rule covers the words it names, so `git push --force` does not cover `git push --force-with-lease` or `git push origin +main`. A command that sets the whole project back, such as `git reset --hard`, can still change a blocked file. A program the command starts can still open the file in another way, so keep what must stay private out of the project folder.
