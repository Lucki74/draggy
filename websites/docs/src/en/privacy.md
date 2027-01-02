---
title: "Privacy and data"
description: "What leaves the machine, what is stored, and where."
section: fix
---

Draggy has no account and sends no telemetry. The requests it makes, such as update checks and model downloads, reach the hosts listed below. Unless you add a cloud provider, the model answering you is a process on your own computer, reached over `127.0.0.1`.

## What does reach the network

| What | Where |
| --- | --- |
| Model downloads | Hugging Face (huggingface.co). Engines come from GitHub |
| Web searches | The provider you pick. Automatic asks a few at once. |
| Pages read or opened | That site |
| Result icons | Each result's own site, not a favicon service |
| Pictures in answers | That site, after you click. Pictures from upload.wikimedia.org, commons.wikimedia.org, images.pexels.com, cdn.pixabay.com and live.staticflickr.com load right away, with no referrer |
| Ad blocker lists | GitHub (uBlock Origin, EasyList and AdGuard lists) and oisd.nl (OISD), in the background while ad blocking is on |
| Cost display prices and exchange rates | GitHub (LiteLLM price list), OpenRouter (model list) and api.frankfurter.dev. GET requests only, with no chat data |
| Speech models | Hugging Face, on first use, or during setup when Voice is ticked |
| Update checks and downloads | GitHub releases |
| Connection check at first setup | Hugging Face, one request, when no model is installed |
| Extensions you switch on | npm, then that service |
| A cloud provider you add | That provider |
| A cloud image model you pick | That provider |
| A cloud voice you agree to | That provider, the assistant's reply text only |
| Signing in with ChatGPT or Claude | OpenAI or Anthropic, through that provider's tool or protocol |
| Claude Code, when a Claude sign-in starts | Anthropic's API, one start-up request |
| Usage of a signed-in Claude or ChatGPT plan | Anthropic or OpenAI, through that provider's tool, when the plan is shown |
| Model icons in Usage and costs | Hugging Face, the avatar of a local model's organization when no family icon fits, kept on disk per organization |
| The list of providers | draggy.org, at most once a day, once a cloud provider is turned on |
| The agent browser on macOS and Linux | Google (storage.googleapis.com), the Chrome for Testing download, after you agree |
| Using GitHub tools | api.github.com for pull requests, issues and CI |
| Smart approvals | Hugging Face for the risk model and GitHub for ONNX Runtime, after you agree |
| No limits | GitHub (uv and llama.cpp), PyPI and Hugging Face, when you build a model on your computer |
| Commands in Docker | Docker Hub, the Debian image, after you agree |
| Remote access | relay.draggy.org, or the relay you set, while remote access is on and you are pairing or have a paired device. It passes encrypted messages it cannot read |

The table lists the requests Draggy makes. Ad-block lists stay on until you switch ad blocking off in the browser pane. Draggy also makes one connection check at first setup, when no model is installed. To send fewer requests, set web search to **Off**, leave extensions off, add no cloud provider, cloud voice or cloud image model. Update checks have no switch. Model downloads and first-use speech models still need the network.

## Where everything is kept

| System | Folder |
| --- | --- |
| Windows | `%APPDATA%\Draggy` |
| macOS | `~/Library/Application Support/Draggy` |
| Linux | `$XDG_DATA_HOME/Draggy`, or `~/.local/share/Draggy` when that is not set |

Inside: `draggy.db` for conversations and settings, `library.db` for the document index, `secrets.bin` for encrypted provider keys and extension credentials (with the key in `secrets.key` on macOS and in the system keyring on Linux), the sign-in folders for ChatGPT and Claude, and folders for created files, chat folders (`chats`), copies of the files in Chat projects (`project-files`), code runs, speech models and installed servers.

Data from Electron-era builds moves into this folder on first launch, including the older `localai` folder. Copy the folder to back it up or move machines, with Draggy closed. Delete it to reset. Credentials in `secrets.bin` are tied to this machine and this user, so type those in again elsewhere.

## The key on Linux

The key that opens `secrets.bin` is in the desktop's keyring, such as GNOME Keyring, KWallet or KeePassXC, and `secrets.key` only names the entry. A copy of the data folder, such as a backup, then opens none of your saved keys. Programs that run under your account can still ask the keyring for it.

Draggy moves the key there by itself, once the keyring is unlocked. Until then the key is in `secrets.key`, and backups from before the move still hold it.

Switch off **Use the system keyring** in **Settings > Data** to write the key to `secrets.key` again. Do this before you reset the keyring or go back to an older version of Draggy, which can't read the key from the keyring.

If your computer signs you in by itself, the keyring usually stays locked after every start, and Draggy can't use your saved keys until you unlock it. To avoid that, unlock it once and then switch the setting off.

`draggy acp` never asks you to unlock the keyring. In a session without a desktop, such as SSH, it can't read keys that have moved unless the keyring is already open there.

If the keyring is gone for good, the saved keys are too. Close Draggy and delete `secrets.key`. Draggy then makes a new key, keeps the old `secrets.bin` under another name, and you enter your keys again.

## Uninstalling

> [!NOTE]
> Uninstalling leaves that folder in place, so a reinstall gets your conversations back. Delete the folder to remove everything Draggy keeps, including the ChatGPT and Claude sign-in folders.
