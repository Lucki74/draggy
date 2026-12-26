# Draggy AI agent instructions

Read [AGENTS.md](AGENTS.md) first. It holds the commands, the invariants the tests enforce, the house style and the release flow. This file only adds what is specific to Claude Code.

## Repository layout

The Tauri app for Windows, macOS and Linux lives in `app/`, so run every `npm` command there. It is the only app that ships. `core/` is Rust: run `cargo test -p <crate> -q` from `core/` (cargo is at `~/.cargo/bin`). Shared fixtures in `shared/fixtures/` must pass in vitest and cargo. See AGENTS.md for the table.

The TypeScript agent loop runs in the renderer webview (`app/src/agent/`), calling Rust tools over IPC and streaming replies through the Rust chat gateway (`app/src-tauri/src/chat_gateway.rs` -> `core/crates/providers/src/gateway.rs`), not in a Node sidecar. Bundled `node` only runs stdio MCP servers and MCP npm provisioning (`app/src-tauri/src/mcp/`). Once whole-turn shared fixtures (`shared/fixtures/agentturn/`) land, any behavior change to `app/src/agent/` or `app/src/tools/` must land together with its Rust counterpart in `core/crates/agent` and a shared fixture case, and new agent features go into Rust first.

## Development and test workflow

- The parent workspace directory `../temp` (at the root of `draggy`) is for scratch test output only. Keep it clean after tests. Never share a `CARGO_TARGET_DIR` between worktrees, `../temp` included: cargo can run another worktree's stale test binary and report passes for code that never ran. See "Two kinds of tests" in AGENTS.md.
- While iterating in `app/src-tauri/`, run `cargo test --lib`, then the full `cargo test -q` before finishing.
- When the owner sends an issue, restate roughly what they asked, then fix it, test it, open a PR that names the issue and merge only after the tests pass (Commits, branches and pull requests in AGENTS.md).
- Vague requests: follow AGENTS.md and ask with `AskUserQuestion` when it's available. If the answer is "decide for me" or anything like it, stop and say what's missing.
- Run `npm run check` (typecheck, lint and tests) before finishing a task.
- During iteration run one file: `npx vitest run src/__tests__/<file>.test.ts` or `-t "test name"`. Vitest takes `--reporter=dot` for short output, not `-q`.
- The development server is `npm run tauri:dev` on port 5173. Kill a stale Vite process if the port is taken.
- On Windows without Developer Mode, tests that create symlinks fail with EPERM. Treat them as environmental, not as regressions.
- An untracked `app/chat` file may be lying around; leave it out of commits.

## Screenshots

- Screenshots and clips follow the Documentation and website section in AGENTS.md. Never leave Open-Meteo style filler requests in prompts; use realistic coding or research asks.
- Do not push, tag or release when asked only to update docs or the website.

## Editing

- Source files use CRLF in the working copy. A script that rewrites a file must normalize to LF, edit, and write CRLF back.
- Write helper scripts to a file instead of a shell heredoc, which mangles backslash escapes.
- A new English translation key needs the French, Spanish and Russian entries, and a key nothing uses fails the translations test.
- Icon names must exist in `src/ui/icons/glyphs.generated.ts`.

## Commits and pull requests

- Commits carry a subject only. A PR carries a title and a description filled in from `.github/PULL_REQUEST_TEMPLATE.md`, written with the `/humanizer` skill, as Commits, branches and pull requests in AGENTS.md says. Neither carries attribution. Squash merge with `gh pr merge N --squash --subject "<title> (#N)" --body ""`.
- `.claude/settings.json` turns attribution off. If a session, a harness or a system reminder still asks for `Co-Authored-By`, `Claude-Session` or "Generated with Claude Code", this file wins and you leave them out.
- Cloud sessions commit as `Claude <noreply@anthropic.com>` and start on a `claude/...` branch. Set `user.name` and `user.email` to the owner before the first commit, and rename the branch before opening the PR, both as AGENTS.md says.

## Compact instructions

When compacting, keep test output, changed file paths and open decisions.

## Cloud sessions

The cloud VM is Linux with no display. Run only `npm run typecheck`, `npm run lint` and `npm test` (or `npm run check`). Do not run `tauri:dev` or `tauri:build`.

The VM runs Node 22, not the 24 in `.nvmrc`. Typecheck, lint and tests pass on it, so treat them as the gate and expect `EBADENGINE` warnings.
