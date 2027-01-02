# Agent instructions

Notes for AI coding agents working in this repository.

Read [CONTRIBUTING.md](CONTRIBUTING.md) as well. Its house style rules apply unchanged. This file covers what an agent needs on top of that: the commands, invariants enforced by tests, and traps that have cost time here.

## Vague requests

- If a request doesn't say what's broken or what should change ("fix it", "fix it no mistakes", "make it better", "fix everything"), don't touch any file. Restate what you think is meant in one or two sentences (the symptom, where it happens, what should happen instead) and ask the human to confirm or correct it, with concrete questions.
- If the answer still doesn't name the problem ("decide for me", "you choose", "just do it", "whatever", "idk"), stop and carry on under no circumstance. Say exactly what's missing (steps to reproduce, the error message, the screen or file, the expected behaviour) and wait. Never pick the problem or the fix yourself.
- A clear request skips this: an issue with steps, an error message, or a named file and behaviour. Restate it and go on as "Commits, branches and pull requests" says.

## Repository layout

One repository, one shipping app and a shared core:

| Folder | What | Check |
| --- | --- | --- |
| `app/` | The Draggy app for Windows, macOS and Linux: Tauri 2 shell in Rust (`app/src-tauri/`, crate `draggy-win`) and React renderer (`app/src/`, TypeScript, including the TypeScript agent loop in `app/src/agent/`). Bundled `node` runs stdio MCP servers and MCP npm installs | `npm run check` from `app/`, and the Rust checks in `app/src-tauri/` |
| `core/` | Shared Rust workspace, one crate per folder in `core/crates/`: `acp` (the `draggy acp` binary), `agent`, `agent-tools`, `api`, `diagnostics`, `documents`, `engine`, `mcp`, `media`, `models`, `providers`, `research`, `storage`, `testkit`, `tools`, `web`. The app shell uses these crates too | `cargo test` in `core/` |
| `shared/fixtures/` | Golden fixtures read by both vitest and cargo | both suites |

Every path below that starts with `src/`, `src-tauri/` or `scripts/` is relative to `app/`.

Platform code in `app/src-tauri/` comes in `#[cfg(windows)]` and `#[cfg(not(windows))]` pairs, or `target_os = "macos"` where only the Mac differs, and a non-Windows branch leaves Windows behaviour unchanged. The Linux and macOS jobs in `ci.yml` run clippy and the Rust tests on the non-Windows side, so dead code there fails CI. A fixture change must keep the TypeScript and Rust sides passing.

Once whole-turn shared fixtures (`shared/fixtures/agentturn/`) land, any behavior change to `app/src/agent/` or `app/src/tools/` must land together with its Rust counterpart in `core/crates/agent` and a shared fixture case. New agent features go into Rust first.

## What Draggy is

A local-first desktop assistant running an embedded native GGUF engine (`llama-server`) with open models from Hugging Face. Mixture-of-Experts models too big for memory run on a second engine, colibri. Pictures come from stable-diffusion.cpp's `sd-server` or from a cloud image model the user picked. No account, no telemetry, and nothing leaves the machine without explicit user action, with the standing exceptions described under Network below. Any change weakening those guarantees is unacceptable.

The desktop app is a Tauri 2 application. The Rust shell is in `app/src-tauri/` (`src/main.rs` is the entry point, `src/lib.rs` sets up the app). The React renderer is in `app/src/`, and the TypeScript agent loop (`app/src/agent/`) runs there in the renderer webview, calling Rust tools over IPC and streaming model replies through the loopback chat gateway in Rust (`app/src-tauri/src/chat_gateway.rs` -> `core/crates/providers/src/gateway.rs`). The bundled `node` binary (`binaries/node` on Windows, `Contents/Resources/node/node` on macOS, `/usr/lib/Draggy/bin/node` on Linux) runs stdio MCP servers and npm provisioning for MCP servers (`app/src-tauri/src/mcp/`).

## Commands

Run every command below from `app/`.

```bash
npm run check
```

Typecheck, lint, and run the test suite (`tsc`, `eslint .`, `vitest run`). The typecheck uses TypeScript 7, installed as `typescript-native`, while `typescript` stays on 6 for ESLint. Use `npm run typecheck`, since `npx tsc` runs 6. Run it before concluding work. CI runs the same check on Node 24, the version in `app/.nvmrc`. CI also runs `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test -q` in `app/src-tauri/`, on Windows, Linux and macOS. It runs the same three in `app/sandbox/` on Linux and macOS.

```bash
npm run tauri:dev
```

Runs `tauri dev`. It stages the sidecars, then starts Vite on port 5173 with hot reload inside the Tauri window. Terminate any stale Vite process holding the port before retrying.

```bash
npm run tauri:build
```

On Windows, stages the sidecar and builds the NSIS installer with `src-tauri/tauri.release.conf.json`, which turns on updater artifacts. The installer lands in `src-tauri/target/release/bundle/nsis/`. The script calls PowerShell, so on macOS and Linux run `bash scripts/fetch-sidecars-unix.sh mac` (or `linux`) once, on macOS also `bash scripts/build-ffmpeg-mac.sh`, then `npm run tauri:build:unix`.

```bash
npm run stage:sidecars
```

Copies `vendor/node/node.exe` into `src-tauri/binaries/` under the target-triple name Tauri expects. It fails when the file does not match the pin in `scripts/node-pin.json`. `vendor/` is git-ignored, so on Windows a fresh clone can run `powershell -NoProfile -ExecutionPolicy Bypass -File scripts/fetch-sidecars.ps1` to fetch and verify the pinned `node.exe`, `ffmpeg.exe`, and `ffprobe.exe`; CI does this with the SHA-256 check in `ci.yml`. The app never downloads node at runtime.

It also copies `vendor/ffmpeg/ffmpeg.exe` and `vendor/ffmpeg/ffprobe.exe`, checked against `scripts/ffmpeg-pin.json`, as the `binaries/ffmpeg` and `binaries/ffprobe` sidecars that index attached videos. For dev, copy them from a local ffmpeg install and update the pin; CI fetches the pinned archive. The app never downloads ffmpeg at runtime, and a debug build falls back to `ffmpeg` on `PATH`.

### macOS

The same app ships for macOS, zipped, signed ad hoc and not notarized. Draggy supports Apple silicon only; the release still ships one universal app, built once per architecture and joined with `lipo`, so Intel Macs are neither tested nor promised. For development, put the `bin/node` from the archive named in `scripts/node-pin-macos.json` at `vendor/node/node`, then:

```bash
npm ci
APPDATA=/tmp/draggy-dev npx tauri dev
npx tauri build --debug
```

Tauri merges `src-tauri/tauri.macos.conf.json` over `tauri.conf.json` on macOS. It builds an `.app` with the VM sandbox launcher at `Contents/Resources/sandbox/draggy-sandbox`, drops the NSIS settings, points the updater at the macOS feed, and stages sidecars with `scripts/stage-sidecars-mac.sh`. ffmpeg and ffprobe come from `vendor/ffmpeg/`, which `scripts/build-ffmpeg-mac.sh` fills by building the LGPL source pinned in `scripts/ffmpeg-pin-macos.json` for both architectures (a few minutes; it needs only Xcode's command line tools, whose Python 3.9 runs the pinned meson, and fetches and builds its own nasm, pkgconf and ninja); only a debug build falls back to the `ffmpeg` on `PATH`. Build the launcher first with `cargo build --release` in `app/sandbox/`: the staging script signs it ad hoc with `app/sandbox/vz.entitlements`, and the release job signs it again after the bundle's `--deep` signing, then checks that the entitlement is there. `src-tauri/Info.plist` is merged into the bundle; without its microphone text macOS refuses the microphone, and Talk and dictation hear nothing.

Without `APPDATA` the data folder is `~/Library/Application Support/Draggy`, the usual macOS data folder. Set `APPDATA` to keep a dev run away from it; the data then goes to `$APPDATA/Draggy`. `APPDATA` does not move the webview's storage: WKWebView keeps it in `~/Library/WebKit/<bundle id>`, or `~/Library/WebKit/draggy-win` under `tauri dev`. The bundle id is `com.draggy.app`, the same as the retired Swift app's, so do not open a built `.app` on a Mac that still has the Swift app's data.

### Linux

The same app ships for x86_64 Linux as a `.deb`, an `.rpm` and an AppImage. For development, Install the Tauri system libraries (`libwebkit2gtk-4.1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev` on Ubuntu), put the `bin/node` from the archive named in `scripts/node-pin-linux.json` at `vendor/node/node`, then run the same `npm ci`, `npx tauri dev` and `npx tauri build --debug` as on macOS.

Tauri merges `src-tauri/tauri.linux.conf.json` over `tauri.conf.json` on Linux. It builds the Linux packages with the VM sandbox launcher, drops the NSIS settings, points the updater at the Linux feed, and stages sidecars with `scripts/stage-sidecars-linux.sh`, which handles ffmpeg the same way as the macOS script, from `scripts/ffmpeg-pin-linux.json`. It ships `node`, `ffmpeg` and `ffprobe` as resources in `/usr/lib/Draggy/bin/` rather than as `externalBin`, which would put them in `/usr/bin` next to the distribution's own `nodejs` and `ffmpeg`.

Without `APPDATA` the data folder is `$XDG_DATA_HOME/Draggy`, or `~/.local/share/Draggy`.

### CMake

The local voice (`core/crates/voice`, feature `native`) builds transcribe.cpp from source, so building the app needs CMake and a C++ compiler on every system. Run cargo from `app/src-tauri/`: its `.cargo/config.toml` keeps that library from being tuned to the machine that builds it.

## Two kinds of tests

The parent workspace directory `../temp` (at the root of `draggy`) is for scratch test output only. Keep it clean after tests.

Never share a `CARGO_TARGET_DIR` between worktrees, and never point it at `../temp`. Cargo names build artifacts after the crate, not the checkout path, and decides what to rebuild from file mtimes. A second worktree can silently run the first one's stale test binary and report passes for code that never ran. Concurrent builds also wait on the same target lock and keep rebuilding each other's crates. Keep one target directory per worktree, which is what cargo does when the variable is unset.

Most tests are pure logic running in Node. Component tests use a `// @vitest-environment jsdom` docblock, render via `@testing-library/react`, and mock the bridge through `src/__tests__/helpers/draggyApi.ts`. Use component tests whenever verifying wiring or lifecycle interactions.

Mocked event subscriptions must return a cleanup function. Returning a promise or boolean causes React to throw `destroy is not a function`.

Rust tests run in `app/src-tauri/tests/` and in the crates under `core/crates/`. `app/sandbox/` is a separate crate with its own `cargo test`. While iterating in `app/src-tauri/`, run `cargo test --lib`: it uses about a third of the CPU because it skips building the integration test binaries. Run the full `cargo test -q` before you finish.

## Security boundaries

The IPC commands the renderer can call live in `app/src-tauri/src/ipc/`. The permissions granted to each webview are listed in `app/src-tauri/capabilities/main.json` and `capabilities/browser-pane.json`. Adding a command or a permission requires deliberate review, and `app/src-tauri/tests/capabilities.rs` checks the capability files.

The renderer runs under the CSP in `app/src-tauri/tauri.conf.json` (`app.security.csp`). `devCsp` applies only to `tauri dev`. Never loosen the production policy. The same file sets the COOP `same-origin` and COEP `credentialless` headers that let ONNX Runtime use threads.

The browser pane has its own capability file, so its permissions stay separate from the main window's.

Sandboxed agent commands run in a VM that shares only the project folder (`core/crates/tools/src/vm/`, wired in `app/src-tauri/src/terminals/vm.rs`): a libkrun VM on Linux, a Virtualization framework VM on Apple silicon Macs (`vm/vz.rs`, set up by `vm/macos.rs`), a WSL container on Windows (`vm/wslc.rs`, set up by `vm/windows.rs`). One per project, booted when a chat that can run commands opens, stopped after five idle minutes, with a throwaway root. On Linux the `draggy-sandbox` launcher (`app/sandbox/`) and libkrun ship in the packages and the guest's disk is downloaded after the user agrees. On Windows WSL is installed behind one UAC prompt after the user agrees, then a restart, and the image tarball is imported as the user, never elevated, since an elevated process has its own WSL image store; `wslc` is called by its full path, because a process started before the install has the old PATH. Where no VM can start, the renderer marks `commandSandbox: "none"` and every command becomes a request the user approves. Draggy supports Apple silicon only on macOS. On an Intel Mac the status is `macos`, so every command asks first and runs on the Mac. Hooks never run in the sandbox: they run on the host in every mode.

On an Apple silicon Mac the same launcher boots the VM with Apple's Virtualization framework (`draggy-sandbox --vz`), started from inside the bundle, as node is; `find_launcher` in `terminals/launch.rs` picks the file. The guest boots the Linux image's arm64 disk with the kernel and initramfs from `app/scripts/sandbox-vz-pin.json`, all three downloaded after the user agrees; core unpacks the disk itself, since a stock Mac has no `zstd`, and each VM boots an APFS clone of it. It follows the Linux backend: no network device in the guest, the proxy for the network, the project's git shared read-only. Apple's Virtualization framework needs the `com.apple.security.virtualization` entitlement, so only the launcher carries it, from `app/sandbox/vz.entitlements`, never the app.

## Architectural invariants enforced by tests

Every child process must be started through the hidden-spawn helpers in `core/crates/tools/src/spawn.rs` (`spawn_hidden`, `hidden_command`). A GUI build has no console, so a bare process spawn can flash a console window. `core/crates/tools/tests/spawn_guard.rs` fails when any other file names the process APIs. Never launch npm packages through `npx` at runtime.

Outbound HTTP requests on behalf of models must pass through the URL policy in `core/crates/web/src/policy.rs`. Only `http:` and `https:` schemes are permitted, and private network addresses are blocked. The policy reads an address as written, so a client for addresses that a model, a page or a public name gave also needs `core/crates/web/src/public_net.rs`, which checks where a name leads.

A cloud or hosted model request is routed through the `draggy-ai` protocol handled in `app/src-tauri/src/chat_gateway.rs`. Provider API keys stay encrypted in `secrets.bin` (`app/src-tauri/src/secrets.rs` over `core/crates/storage/src/secrets.rs`; on macOS and Linux the key comes from `core/crates/storage/src/secrets/key_file.rs`) and are never returned to the renderer or written to logs. Cloud image and voice requests are the exception to the gateway: `app/src-tauri/src/images/cloud/` and `app/src-tauri/src/tts/cloud/` send them from the Rust process to the provider the user picked, with the key from that store, and hand the renderer only picture bytes or PCM frames.

Four languages remain in parity: English (`en`), French (`fr`), Spanish (`es`), and Russian (`ru`). `src/__tests__/translations.test.ts` enforces identical key sets across all four. Do not use machine translation; each table maintains its own register.

### Network

Packaged builds check for updates at launch and every six hours after that (`app/src-tauri/src/ipc/updater.rs`). With the Auto-update at startup setting on (`autoUpdate`, the default), the launch check runs in the startup splash (`app/src-tauri/src/splash.rs`, page `app/splash.html`): it waits at most 3 seconds for an answer, downloads and installs a found update with a progress line and restarts, and its skip button leaves the update to the app, which offers it under Updates in Settings, General. The splash opens the main window once the update step is done and closes when the renderer signals `splash:main-ready`, or after 15 seconds. Debug builds play a fake run with `DRAGGY_SPLASH_MOCK=update|error|offline|updated`. The six-hour checks start after the splash, the first at once when the splash got no answer (setting off, timeout, skip, or the "updated" notice). Checks in the app never download: a found update waits under Updates and in the title bar's indicator until the user installs it, and a failed background check leaves it there. Each check also runs the engine updater (below). All three systems use the Tauri updater plugin. Each reads its own signed feed from the latest release. Failures are logged and never block launch. Debug builds do not check.

The cost display keeps its rate card current through `app/src-tauri/src/pricing/`. It sends GET requests only, to the fixed URLs defined there (the LiteLLM price list on raw.githubusercontent.com, the OpenRouter model list, and api.frankfurter.dev for exchange rates), with no body, no cookies and nothing taken from a chat. A failed or implausible download never replaces the bundled snapshot at `shared/pricing/prices.json`. Do not add hosts, methods or payloads to this path, and do not reuse it for anything else. The user can switch the refresh off in Settings.

The ad-block lists are fetched from raw.githubusercontent.com in the background (`app/src-tauri/src/browser/adblock.rs`), whether or not blocking is on. Treat that host list as part of the network policy.

Remote access (`app/src-tauri/src/ipc/remote.rs`, `core/crates/remote`) uses the relay at `wss://relay.draggy.org` (`DEFAULT_RELAY` in `core/crates/remote/src/pairing.rs`); an advanced override, hidden by default in Settings > Remote access, points it at another relay. The app makes no relay connection until the user starts pairing or has a paired device, and the toggle in that tab or Revoke all closes it. While connected it keeps one WebSocket open to that relay and to no other host, and it carries nothing for a device until that device is paired by QR code or link. A paired device then gets the interface, chats, code sessions, project files, git, terminals, models and extensions. The relay is `core/crates/relay` (`draggy-relay`), which anyone can run. It forwards Noise ciphertext between the app and its devices, so it never sees a key, a prompt or a reply, and it checks that an app owns its room before letting it in. It serves only the small loader in `shared/remote-client`. The interface itself (`app/src/remote/ui`, built by `npm run build:remote` as part of `npm run build`) comes from the computer over the encrypted link. Pairing uses `Noise_IKpsk1` with the QR code's one-time secret, which expires after 10 minutes, and later sessions use `Noise_IK` with keys pinned at pairing. The loader still comes from the relay, so a relay you don't control could serve a changed one: tell users to run their own relay or pick one they trust. Revoking every device makes a new key and room, so old QR codes and device keys stop working. Device requests go through the same permission rules as any chat, and any paired device can answer a pending approval. `app/src/remote/protocol.ts` names every call a device can make and `app/src/remote/host.ts` answers them; anything else is refused. Never add a call that reaches settings, API keys or lasting approvals.

Render redeploys `relay.draggy.org` when a commit on `main` changes `core/crates/relay/**`, `core/crates/remote/**`, `shared/remote-client/**` or `core/Cargo.toml`. A change to `core/Cargo.lock` alone needs a manual deploy.

Diagnostics protect privacy through dual-file logging and hashing. Operational logs write to `app.log`, while verbose traces write to `debug.log`. Sensitive text payloads are SHA-256 hashed and truncated before disk write. Stream chunks are recorded by token length only (`core/crates/diagnostics`).

Logging rules: the renderer uses `logSwallow` instead of a silent `catch` (`src/__tests__/silentCatches.test.ts`), and `src/__tests__/logger.test.ts` covers the logger. Keys, OAuth codes and tokens never reach disk in any form, and prompts, replies and file contents appear only as hashes or lengths. To follow one chat turn, run `npm run logs:turn <cid>`.

Single instance enforcement: `app/src-tauri/src/lib.rs` registers the single-instance plugin, so a second launch does not start a second app.

One local engine runs at a time. In the Rust core, `core/crates/engine/src/engine_host.rs` routes a model format to its engine (`engine_for_format`) and hands the slot between llama.cpp and colibri. An MLX model never falls back to llama.cpp, and MLX is Apple silicon only. The runner table is pinned by `shared/fixtures/runner-table.json`. An NVIDIA card with its driver takes the CUDA build and any other card the Vulkan build: llama.cpp's ROCm builds need AMD's runtime libraries and run on the CPU without them. At a model start, `server_for_start` replaces a CPU build on a PC with a card, and a ROCm build only when `card_probe` finds it does not compute on the card, at most once per app run. Bring ROCm back only for a card where it is measured faster than Vulkan.

Everything the app downloads and later runs is checked against a SHA-256 first: the llama.cpp engine against GitHub's published digest, from a release and files at least a day old under `github.com/ggml-org/llama.cpp/releases/download/` (when GitHub answers but refuses the release list, a first install takes the build pinned with its hashes in `core/crates/engine/src/known_release.json`; replace it together with the `--help` text in `core/crates/engine/tests/help/`), the colibri archives against the release's `SHA256SUMS.txt`, the image engine archives against hashes pinned in `core/crates/engine/src/sd_runner.rs`, large-model files against the Hugging Face manifest, the command sandbox's guest image (the disk on Linux and macOS, the tarball on Windows) against `app/scripts/sandbox-image-pin.json` (`core/crates/tools/src/vm/setup.rs`), and the macOS guest's kernel and initramfs against `app/scripts/sandbox-vz-pin.json`, fetched only after the user agrees, from the app's own `b-N` release, then the newest build release, then the `sandbox-image-*`, `sandbox-krun-*` or `sandbox-vz-*` release that held it before. libkrun ships in the Linux packages: `stage-sidecars-linux.sh` checks it against `sandbox-krun-pin.json` at build time. Every build release carries all the sandbox files; see "The sandbox files" in [RELEASING.md](RELEASING.md).

Large-model planning, speed history and diagnostics stay free of prompts and replies. They hold hardware, plans, speeds and counts only. Keep new hardware and disk probes parseable from saved output, so they can be tested from fixtures.

Each app check also runs `core/crates/engine/src/engine_updater.rs` (`check_engine` in `app/src-tauri/src/ipc/gguf.rs`), which looks for a llama.cpp build at most every three days, or whenever the user presses Check for updates. It keeps the installed kind of build (CUDA, Vulkan, CPU, or ROCm once `card_probe` found it computes on the card), except that a Vulkan or CPU folder moves to CUDA once an NVIDIA driver is present; a ROCm folder not yet probed waits for the probe at the next model start, which also repairs one that fails it. The build must pass the first install's rules (`settled` and `verifiable` in `binary_manager.rs`): the release and each file at least a day old, each file from `github.com/ggml-org/llama.cpp/releases/download/` with a sha256 published by GitHub, reading up to three pages when newer releases are not yet settled. A found build is recorded in `engine.json` (`available`) with its files for this machine. With Auto-update at startup on and no chat or embedding server running from the engine folder, it downloads the build, checks the sha256, probes `--version` and swaps it in with setup's renames (`replace_engine`); the old engine is deleted right after (and a newly swapped ROCm build is probed on the card at the next model start). With Auto-update at startup off, it downloads nothing and Updates names the build with an Install button. Inside the three days a check makes no request: it reports the recorded build, or installs it from the record once allowed. A failed install stays under Updates. A swap stopped between its two renames is put back by the next check or model start, and an old engine the swap could not delete is removed by the next check.

Token repetition detection: runaway loops and repetitive refusal tails are halted in real time by `src/agent/repetition.ts` (`src/__tests__/repetition.test.ts`).

First-run onboarding: `src/onboarding/` requires user confirmation before it starts any engine or model download (`src/__tests__/onboarding.test.tsx`). Existing settings, models or chats adopt the install without re-prompting.

Logical layout classes: interface styles use logical CSS properties (`ms-`, `ps-`, `start-`, `text-start`, `border-s`) rather than physical left/right classes, enforced by `src/__tests__/rtl.test.tsx`.

Reasoning models must provide answers after tool calls: `agentLoop` prompts for a final answer if internal reasoning finishes silently after tool runs (`src/__tests__/agentLoop.test.ts`).

Next-step announcements are not replies: if a model finishes a turn only announcing intent, `src/agent/announcement.ts` prompts the model to execute the action.

Immediate turn cancellation: aborting via Escape or the Stop button halts running tool tasks and stops subsequent engine requests (`src/__tests__/agentLoop.test.ts`).

Provider isolation: remote provider models (`@instance/model`) bypass local engine allocation. Provider state attaches only to outgoing requests for that provider (`src/__tests__/providers.test.ts`).

Compact system prompts: `buildSystemPrompt` defaults to the `compact` profile for local engines, pinned by snapshots in `src/__tests__/promptProfile.test.ts`.

### Compatibility with the Electron build

Old Electron installs still exist, so a few formats and feeds must stay as they are. Do not change them without a migration plan.

- The database: the storage schema in `core/crates/storage/src/schema.rs` is additive, so the last Electron release can still open a database the Tauri build wrote. `app/src-tauri/tests/rollback.rs` opens a v1.2.7 fixture to check this.
- Secrets: `core/crates/storage/src/secrets.rs` reads and writes Electron's `secrets.bin` in the same `v10` AES-GCM layout and key location, so saved keys survive the move.
- Updates: the release job also writes a bridge `latest.yml` into the `b-N` release, which Electron installs read. See [RELEASING.md](RELEASING.md).

## House style

Match the surrounding file style. Specific constraints:

- Comments explain why, never what. Maximum two lines per comment, twenty-five words per line maximum, including JSDoc headers.
- Every comment is two lines long at most, without exception.
- Line endings are CRLF in source files.
- Avoid new dependencies unless strictly necessary.
- Keep core logic isolated from hardware APIs to enable headless Node testing.

### Readable code

- Names say what the thing holds: `retryCount`, `modelPath`, `chunk`, `error`. Avoid `t`, `d` or `tmp2`. This covers variables, parameters, closure and arrow arguments, catch bindings and function names.
- Short names are allowed only here: `i`, `j`, `k` as loop counters; `x`, `y`, `z` for real coordinates or maths; `_` for a value you ignore; `a`, `b` in sort and compare callbacks. Single uppercase generic parameters (`T`, `K`, `V`) are fine. Everything else gets a word: `catch (error)`, `.map((model) => ...)`.
- No cryptic abbreviations: `settings` over `cfg`, `message` over `msg`, `button` over `btn`, `response` over `res`. Common ones stay (`id`, `url`, `api`, `ipc`, `json`, `html`, `css`, `cpu`, `gpu`, `vm`, `mcp`, `llm`, `tts`, `i18n`), and so do names fixed by an outside API or by existing code.
- No dead code: no commented-out code, no debug output left from testing (`console.log`, `dbg!`, `println!`), no unused helpers.
- Leave existing names alone unless the task is about them. Rename only what you write or rewrite.
- The PR rules check warns about new single-letter names on the lines a PR adds.

## Verification

Evidence is required before concluding work:
- Guard tests must be verified against injected regressions to ensure they fail when broken.
- Measure behavior from packaged or GUI processes when testing window or process visibility.
- Note any environment-specific limitations (such as update checks being disabled in debug builds).

## Commits, branches and pull requests

When the owner sends a GitHub issue, first restate roughly what they asked. Then fix it, test that the fix works and that nothing else broke, open a PR, and merge it once the tests pass. Never merge a fix you have not tested.

Every PR description follows `.github/PULL_REQUEST_TEMPLATE.md`, as contributors' PRs do: what and why in a sentence or two with `Fixes #N` when there is an issue, the changes as a short list, the AI box ticked with the model and tool, and anything else only when there is something to say. Write the prose with the `/humanizer` skill. Commits keep a subject only.

A PR that changes what the user sees shows it: a screenshot from before and one from after, of the same screen with the same content, window size and theme. Something new needs only the after. Look at every picture before you add it, and keep private names, paths and chats out of it. Put the files in a folder named after your branch on the `pr-assets` branch, never in the change itself, and link them under "Anything else" with `![what it shows](https://raw.githubusercontent.com/Lucki74/draggy/pr-assets/<branch>/<file>.png)`. If you can't push there, drag them into the description on GitHub.

- Always start a change in a new git worktree on its own branch from an up-to-date `main` (`git worktree add -b <branch> ../<folder> origin/main`). The main checkout often holds the owner's uncommitted work, so leave it alone.
- No AI attribution anywhere: commits, PR titles and descriptions, PR comments, review replies, code, docs. That means no `Co-Authored-By:` line naming an AI tool, no `Made-with:` or `Claude-Session:` trailer, no "Generated with ..." footer, no 🤖, and no session or task links (`claude.ai/code/...`, `chatgpt.com/codex/...`).
- The AI box in `.github/PULL_REQUEST_TEMPLATE.md` is the one place to say a change was made with AI. Fill it in honestly: tick it, name the model and the tool. That box is disclosure and it stays.
- If your tool adds attribution by default, switch it off or delete it before you push. A tool default is no reason to keep it.
- Commits are authored by the human who asked for the change. If `git config user.email` is an AI or bot address (`noreply@anthropic.com`, `cursoragent@cursor.com` and the like), set the human's name and GitHub noreply address before the first commit. `gh api user --jq '"\(.id)+\(.login)@users.noreply.github.com"'` prints the address.
- Name branches after the change, lowercase with hyphens: `fix-token-speed`. No tool prefix (`claude/`, `codex/`, `copilot/`, `cursor/`, `gemini/`, `devin/`, `jules/`). If a cloud session only lets you push its own prefixed branch, rename it on GitHub before you open the PR: `gh api -X POST repos/<owner>/<repo>/branches/<old>/rename -f new_name=<new>`.
- No AI notes in code comments ("generated by Claude", "AI-written", "Codex added this").
- The PR rules check (`scripts/check-pr-rules.mjs`) enforces all of this. When it fails, fix what it names. Don't work around it.

## Releases

Releases are cut from the Release workflow (`release.yml`, run by hand on `main`). The workflow picks the next build number from the `b-N` tags and builds the app as `3.0.N`. Do not tag or publish a release unless asked. Detailed instructions are in [RELEASING.md](RELEASING.md).

## Documentation and website

The public website lives in `websites/www` and the documentation in `websites/docs`, each with its own AGENTS.md. Vercel builds each one from its folder. Draggy interfaces use Phosphor icons (`@phosphor-icons/core`), while the website maintains its own icon builds.

Documentation screenshots come from `npm run shots` (the docs screenshots) and `npm run clips` (the website clips). They start a dev build of the app with WebView2 remote debugging on 127.0.0.1, attach through `scripts/tauri-app.cjs` and run on a throwaway data folder. Screenshots go to `websites/docs/assets/img` and clips to `websites/www/assets/clips` (Git LFS).

- Set `TEMP` and `TMP` to a neutral folder such as `C:\demo` first, so settings screenshots do not show your user name.
- Look at every generation-dependent shot before publishing it.
- Each build's release notes replace the previous ones: keep only the notes file for the current build, `.github/RELEASE-NOTES-BUILD-X.md` during preparation and `.github/RELEASE-NOTES-BUILD-<n>.md` once the build number is set.

## Waiting on slow commands

- Send quick calls (`git diff`, `ls`, reading a file) on their own, not in the same batch as a build or a test suite. Many agent tools hold a batch back until its slowest call is done, so a read that takes a tenth of a second can cost minutes.
- Run a command that takes longer than about 30 seconds in the background if your tool can, keep working, and act on its completion notice. Don't wait with `sleep` or a polling loop.
- When nothing sends a notice, such as a CI run, wait on the condition itself, in the background if your tool can (`gh run watch --exit-status`, `gh pr checks --watch`), rather than sleeping for a guessed time. Without `--exit-status`, `gh run watch` succeeds even when the run failed.

## Environment notes

- Bash heredocs can consume backslash escape characters; write Python or Node helper scripts when authoring complex strings.
- PowerShell collections evaluate empty arrays to `$null`. Use hashtables when comparing sets.
- Node 25 includes a native `localStorage` global that conflicts with jsdom; `src/__tests__/helpers/setup.ts` isolates it.
- Cargo lives in `~/.cargo/bin`. Add it to `PATH` in Git Bash before running Rust commands.
- An installed copy of Draggy and a dev build can share data folders and the single-instance lock. Close the installed copy before a dev launch.
