import type { Workspace } from "../../types";

/** A machine with everything a settings page can show: GitHub, a sandbox, a risk model, trusted sites. */

export const PROJECT: Workspace = {
  id: "weather",
  name: "weather-cli",
  kind: "project",
  rootPath: "/Users/ann/weather-cli",
  permissionMode: "acceptEdits",
  settings: {},
  grants: [],
  createdAt: 0,
  updatedAt: 0,
};

const TIER = { packages: ["git"], downloadBytes: 1, sizeBytes: 1 };

export function fillSettingsWorld() {
  const api = window.draggy as unknown as Record<string, unknown>;
  const answer = (value: unknown) => async () => value;
  const part = (name: string, calls: Record<string, unknown>) => {
    const real = api[name] as Record<string, unknown> | undefined;
    api[name] = new Proxy(calls, { get: (target, key) => (key in target ? target[key as string] : real?.[key as string]) });
  };
  part("sandbox", {
    status: answer({ state: "ready", selectedTier: "minimal", tier: "minimal", tiers: [{ ...TIER, id: "minimal" }, { ...TIER, id: "full" }] }),
    backend: answer({ choice: { backend: "docker" }, docker: { installed: true, ready: true, pinned: "debian" }, sshHosts: [] }),
    image: answer({ name: "debian-13", suite: "trixie" }),
    onProgress: () => () => {},
    onStatus: () => () => {},
  });
  part("shell", { list: answer({ shells: ["bash", "zsh"] }) });
  part("cli", { status: answer({ state: "free", link: "/usr/local/bin/draggy", onPath: true }) });
  part("db", { stats: answer({ stats: { chats: 2, messages: 8, attachments: 1, attachmentBytes: 2048 } }) });
  // One object each, since the page reads them again whenever they change.
  part("pricing", { status: answer({ success: false }), table: answer({ success: false }), onUpdated: () => () => {} });
  part("metrics", { summary: answer({ success: false }), onChanged: () => () => {} });
  part("lsp", { servers: answer([]), settings: answer({ warnings: true }) });
  part("github", { status: answer({ signedIn: false, deviceFlow: true, login: null }) });
  part("risk", { status: answer({ supported: true, installed: true, model: "risk", size: 1 }) });
  part("browserAgent", { trustedSites: answer(["https://example.com"]) });
  part("browserDriver", { status: answer({ state: "missing", bytes: 1 }), onStatus: () => () => {}, onProgress: () => () => {} });
  part("remote", {
    status: answer({ relay: "", defaultRelay: "wss://relay", enabled: false, running: false, connected: false, error: "", pairing: null, devices: [] }),
    onStatus: () => () => {},
  });
}
