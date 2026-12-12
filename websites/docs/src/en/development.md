---
title: "Building and architecture"
description: "Running from source, the layout of the code, and the two boundaries."
section: reference
---

## Prerequisites

- **Windows**: Visual Studio C++ Build Tools and WebView2.
- **macOS**: Xcode Command Line Tools.
- **Linux**: `libwebkit2gtk-4.1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev`, plus `rpm` to build the rpm package.

## Running from source

```bash
cd app
npm install
npm run tauri:dev
```

`tauri dev` stages the pinned `node` sidecar, then starts Vite on port 5173 with hot reload inside the Tauri window. The pin comes from `app/scripts/node-pin.json` on Windows, `node-pin-macos.json` on macOS and `node-pin-linux.json` on Linux. If a stale Vite process holds the port, the next launch fails, so stop it first.

```bash
npm run check
```

Typecheck, lint and the tests (`tsc -b`, `eslint .`, `vitest run`). CI runs the same command, plus `cargo fmt --check`, `cargo clippy` and `cargo test` in `app/src-tauri/`. On Windows, `npm run tauri:build` stages the sidecar and writes the NSIS installer into `src-tauri/target/release/bundle/nsis/`. On macOS and Linux, use `npx tauri build`.

## How it is laid out

| Folder | Holds |
| --- | --- |
| `core/` | Shared Rust workspace, one crate per folder in `core/crates/`: `acp` (`draggy acp`), `agent`, `agent-tools`, `api`, `diagnostics`, `documents`, `engine`, `mcp`, `media`, `models`, `providers`, `research`, `storage`, `testkit`, `tools` and `web` |
| `app/` | The Draggy app for Windows, macOS and Linux: `src-tauri/` for the Rust shell and `src/` for the React frontend |
| `shared/` | Shared fixtures, pricing data and app icons |

## The two boundaries

The first is the Tauri capability files. `app/src-tauri/capabilities/main.json` lists what the main window may call, and `browser-pane.json` grants the browser pane nothing. The renderer reaches the filesystem, network and database only through the commands in `app/src-tauri/src/ipc/`. Adding a command or a permission is a deliberate act, and `app/src-tauri/tests/capabilities.rs` checks the files.

The second is the Content Security Policy in `app/src-tauri/tauri.conf.json` (`app.security.csp`). It applies to Draggy's own window. `devCsp` applies only under `tauri dev`. Pages the browser pane opens are not under this policy, so they are kept apart from the main window.

## Logging and diagnostics

Draggy keeps two rotating logs in the application data folder (`logs/`):

- **`app.log`**: Lifecycle events, model management and errors. Prompts and replies are reduced to hashes and lengths, and secrets are scrubbed.
- **`debug.log`**: A more detailed trace. Streaming output is recorded by length, not by text.

Logs rotate at 5 MiB and keep three archives. To see them, open `Settings → Diagnostics → Open log folder`, or set `LOG_LEVEL=DEBUG` or `DEBUG_LOG_LEVEL=DEBUG` for the most detail. For a bug report, use `Settings → Diagnostics → Export diagnostics`.

## Inference engine

Draggy runs local models with an embedded engine:

- **GGUF (llama.cpp)**: Runs `.gguf` model files in a hidden `llama-server` child process on port `11435`. On Windows and Linux, an NVIDIA card with its driver gets the CUDA build and any other graphics card gets the Vulkan build. When no graphics memory is found, as with Intel graphics on Linux, it gets the CPU build. Only one local engine runs at a time.

[CONTRIBUTING.md](https://github.com/Lucki74/draggy/blob/main/CONTRIBUTING.md) has the rest, and [SECURITY.md](https://github.com/Lucki74/draggy/blob/main/SECURITY.md) covers reporting a vulnerability.

The website and this documentation live in the app repository, under [websites/www](https://github.com/Lucki74/draggy/tree/main/websites/www) and [websites/docs](https://github.com/Lucki74/draggy/tree/main/websites/docs).
