// @vitest-environment node
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";

const sha = (text: string) => createHash("sha256").update(text).digest("hex");
const script = path.join(__dirname, "../../scripts/fetch-krun.sh");
const made: string[] = [];
afterEach(() => made.splice(0).forEach((dir) => fs.rmSync(dir, { recursive: true, force: true })));

// A curl that serves $LATEST for the newest build release and $OLD for any other URL; empty means 404.
const fakeCurl = `#!/usr/bin/env bash
while [ $# -gt 0 ]; do case "$1" in -o) out="$2"; shift 2 ;; -*) shift ;; *) url="$1"; shift ;; esac; done
echo "$url" >> "$ASKED"
case "$url" in */latest/download/*) body="$LATEST" ;; *) body="$OLD" ;; esac
[ -n "$body" ] || exit 22
printf '%s' "$body" > "$out"
`;

/** Runs a copy of fetch-krun.sh against a pin for `krun` bytes; returns its exit status, the URLs asked and the file. */
function run(served: { latest?: string; old?: string }, already?: string) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "fetch-krun-"));
  made.push(root);
  fs.mkdirSync(path.join(root, "scripts"));
  fs.mkdirSync(path.join(root, "bin"));
  fs.copyFileSync(script, path.join(root, "scripts/fetch-krun.sh"));
  const pin = { libkrun: { version: "1.2" }, libkrunfw: { version: "3.4" }, amd64: { file: "k.tar.zst", sha256: sha("krun") } };
  fs.writeFileSync(path.join(root, "scripts/sandbox-krun-pin.json"), JSON.stringify(pin));
  fs.writeFileSync(path.join(root, "bin/curl"), fakeCurl, { mode: 0o755 });
  const dest = path.join(root, "vendor/krun/k.tar.zst");
  if (already !== undefined) {
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.writeFileSync(dest, already);
  }
  const asked = path.join(root, "asked");
  const env = { ...process.env, PATH: `${path.join(root, "bin")}:${process.env.PATH}`, ASKED: asked, LATEST: served.latest ?? "", OLD: served.old ?? "" };
  let status = 0;
  try {
    execFileSync("bash", [path.join(root, "scripts/fetch-krun.sh")], { env, stdio: "pipe" });
  } catch (error) {
    status = (error as { status: number }).status;
  }
  const urls = fs.existsSync(asked) ? fs.readFileSync(asked, "utf8").trim().split("\n") : [];
  return { status, urls, file: fs.existsSync(dest) ? fs.readFileSync(dest, "utf8") : undefined };
}

const latest = "https://github.com/Lucki74/draggy/releases/latest/download/k.tar.zst";
const old = "https://github.com/Lucki74/draggy/releases/download/sandbox-krun-1.2-3.4/k.tar.zst";

describe.skipIf(process.platform === "win32")("fetch-krun.sh", () => {
  it("keeps a copy that matches the pin without asking anywhere", () => {
    expect(run({ latest: "krun" }, "krun")).toEqual({ status: 0, urls: [], file: "krun" });
  });

  it("takes the newest build release first", () => {
    expect(run({ latest: "krun", old: "krun" })).toEqual({ status: 0, urls: [latest], file: "krun" });
  });

  it("falls back to the old release when the newest build has no such file", () => {
    expect(run({ old: "krun" })).toEqual({ status: 0, urls: [latest, old], file: "krun" });
  });

  it("replaces a copy that does not match, and moves on from bytes that do not either", () => {
    expect(run({ latest: "other", old: "krun" }, "stale")).toEqual({ status: 0, urls: [latest, old], file: "krun" });
  });

  it("fails and leaves nothing when no source has the pinned bytes", () => {
    expect(run({ latest: "other" })).toEqual({ status: 1, urls: [latest, old], file: undefined });
  });
});
