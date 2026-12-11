# Contributing to Draggy

Draggy is a small project and I have pretty strong opinions about where it goes, so most of this file is about that.

## Normal developers

### Open an issue first for big stuff

Bug fixes, translation fixes and small improvements can go straight to a pull request. For a new feature, a new dependency, or anything that changes what happens on first launch, open an issue first. I say no to a lot of reasonable ideas on purpose, and it's better to find that out before you write the code.

Draggy works fully offline by default, with no analytics and no account. Anything that sends data somewhere, like an optional cloud feature, needs an issue first, and it has to stay opt-in.

## Who reviews your pull request

Me or a co-maintainer. Who they are and what each role can do is in [MAINTAINERS.md](MAINTAINERS.md). Any of us can merge a pull request once CI is green and someone other than the author approved it. A few paths, like `.github/` and the release files, need my review whatever happens, and GitHub asks for it automatically through [CODEOWNERS](.github/CODEOWNERS).

If nobody has answered after a week, leave a comment on the pull request. That isn't rude, things just get missed.

## Finding something to work on

Issues labelled `good first issue` are small and well scoped. `help wanted` means I'd like the change but don't have time for it. Leave a comment before you start so two people don't end up writing the same fix. If you claimed an issue and can't finish it, say so and someone else can pick it up.

### Getting it running

You need Node 24 (the version in `app/.nvmrc`, same as CI) and the Rust toolchain for the Tauri shell, plus the system pieces Tauri needs on your platform:

- Windows: the Visual Studio C++ Build Tools and WebView2 (already on Windows 11).
- macOS: the Xcode Command Line Tools (`xcode-select --install`).
- Linux: `libwebkit2gtk-4.1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev` on Ubuntu, and `rpm` if you build the `.rpm`.

Run everything below from `app/`.

```bash
cd app
npm install
```

The app ships a pinned `node` binary for stdio MCP servers, MCP npm provisioning (`app/src-tauri/src/mcp/`), and the unused `run-code` JavaScript runner (`app/src-tauri/src/ipc/code_runner.rs`). `vendor/` is git-ignored, so before the first run, grab the version listed in the pin file for your system and put it in `app/vendor/node/`. CI downloads the same file and checks its SHA-256.

| System | Pin file | File |
| --- | --- | --- |
| Windows | `app/scripts/node-pin.json` | `node.exe` |
| macOS | `app/scripts/node-pin-macos.json` | `node` |
| Linux | `app/scripts/node-pin-linux.json` | `node` |

```bash
npm run tauri:dev
```

That stages the sidecar, then starts Vite on port 5173 with hot reload inside the Tauri window.

### Before you open a pull request

```bash
npm run check
```

That runs the typecheck, the linter and the tests. CI runs the same command on every pull request on Windows, and the Rust format, clippy and test checks on Windows, macOS and Linux. Pull requests get squash merged.

Tests run without a GPU and without a Tauri window, so keep new logic away from the hardware and the window shell, that way it stays testable.

### Website and docs

The website and the docs live in this repo: [websites/www](websites/www) for draggy.org and [websites/docs](websites/docs) for docs.draggy.org. Each has its own README and AGENTS.md.

### Architecture and boundaries

The folder layout is in the [docs](https://docs.draggy.org/development). Two boundaries matter more than the rest:

- The Tauri capabilities in `app/src-tauri/capabilities/` and the IPC commands in `app/src-tauri/src/ipc/` are the only way the renderer reaches the filesystem, the network and the database.
- The Content Security Policy in `app/src-tauri/tauri.conf.json` covers the app's own webview. Never loosen it.

Every child process has to start through the hidden-spawn helpers in `core/crates/tools/src/spawn.rs`. Never use `npx` at runtime.

The TypeScript agent loop (`app/src/agent/`) runs in the renderer webview, not in a Node sidecar. It calls Rust tools over IPC and streams model replies through the loopback chat gateway in Rust (`app/src-tauri/src/chat_gateway.rs` -> `core/crates/providers/src/gateway.rs`). Once whole-turn shared fixtures (`shared/fixtures/agentturn/`) land, any behavior change to `app/src/agent/` or `app/src/tools/` must land together with its Rust counterpart in `core/crates/agent` and a shared fixture case, and new agent features go into Rust first.

Pictures come either from a cloud provider the user picked or from stable-diffusion.cpp's `sd-server`, a hidden child process on `127.0.0.1` that the engine crate in `core/crates/engine/` manages. Its tests run against a fake server started as a real child process, so they need no binary and no GPU. Please keep it that way.

Models too big for memory run on colibri, a second engine managed by the same crate. Its tests use fakes too, so no engine, no GPU and no huge download. Only one local engine runs at a time (`core/crates/engine/src/engine_host.rs`). The user side of all this is on [docs.draggy.org](https://docs.draggy.org).

### Style

- Match the file you're editing.
- Source files use CRLF line endings. ESLint checks the renderer.
- Don't add a dependency unless you really need it.

### Translations

Draggy is in English, French, Spanish and Russian. CI checks that every language has exactly the keys English has. No machine translation please, and each language keeps its own register (`vous` in French, `tú` in Spanish, `вы` in Russian).

## Vibe coders

This part is for you if an AI agent writes your change. Everything under Normal developers applies to you too; this covers what's different.

Your agent reads [AGENTS.md](AGENTS.md). Claude Code also reads [CLAUDE.md](CLAUDE.md), and Gemini CLI reads [GEMINI.md](GEMINI.md).

Tell it what's wrong rather than "fix it": what you did, what happened, what you expected, and the error message if there is one. If you can't say, the agent asks, and it won't start until you answer. "Decide for me" doesn't count as an answer.

You're the author. Read the whole diff before you open the pull request and be ready to explain any line of it.

Please leave the AI badges out: no Co-Authored-By trailers, no "Generated with" footers, no session links, no `claude/`-style branch names and no commits authored as the AI. A check runs on every pull request, fails on these and tells you how to fix them.

Do tick the AI box in the pull request template and name the model and the tool. That's where AI use goes, and it's welcome there.

Names need to be readable. The same check warns about new one-letter variables.

Run `npm run check` yourself before you open the pull request.

## License

Draggy uses the [Apache License 2.0](LICENSE). By contributing, you agree your code is under Apache 2.0 too, and that the [NOTICE](NOTICE) file crediting Draggy stays.

## Releases

I cut builds from the Release workflow. How that works is in [RELEASING.md](RELEASING.md).
