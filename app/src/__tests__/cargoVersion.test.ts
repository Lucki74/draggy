// @vitest-environment node
import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
// @ts-expect-error plain script, no types
import { setLockVersion, setManifestVersion } from "../../scripts/cargo-version.mjs";

const read = (relative: string) => fs.readFileSync(path.resolve(import.meta.dirname, relative), "utf8");
const changedLines = (before: string, after: string) => {
  const old = before.split(/\r?\n/);
  return after.split(/\r?\n/).filter((line, index) => line !== old[index]);
};

const MANIFEST = `[package]
name = "draggy-win"
version = "3.0.0"
edition = "2024"

[dependencies]
serde = { version = "3.0.0" }

[dependencies.extra]
version = "3.0.0"
`;

const LOCK = `[[package]]
name = "draggy-tools"
version = "3.0.0"

[[package]]
name = "draggy-win"
version = "3.0.0"
dependencies = [
 "draggy-tools",
]
`;

describe("cargo-version", () => {
  it("sets the [package] version and leaves dependency versions alone", () => {
    const next = setManifestVersion(MANIFEST, "3.0.21");
    expect(next).toBe(MANIFEST.replace('name = "draggy-win"\nversion = "3.0.0"', 'name = "draggy-win"\nversion = "3.0.21"'));
    expect(changedLines(MANIFEST, next)).toEqual(['version = "3.0.21"']);
  });

  it("keeps CRLF line endings", () => {
    const crlf = MANIFEST.replace(/\n/g, "\r\n");
    expect(setManifestVersion(crlf, "3.0.21")).toBe(setManifestVersion(MANIFEST, "3.0.21").replace(/\n/g, "\r\n"));
    const lock = LOCK.replace(/\n/g, "\r\n");
    expect(setLockVersion(lock, "3.0.21")).toBe(setLockVersion(LOCK, "3.0.21").replace(/\n/g, "\r\n"));
  });

  it("sets only the app crate's lock entry", () => {
    const next = setLockVersion(LOCK, "3.0.21");
    expect(next).toContain('name = "draggy-tools"\nversion = "3.0.0"');
    expect(next).toContain('name = "draggy-win"\nversion = "3.0.21"');
    expect(changedLines(LOCK, next)).toEqual(['version = "3.0.21"']);
  });

  it("is the same when run twice", () => {
    const once = setLockVersion(LOCK, "3.0.21");
    expect(setLockVersion(once, "3.0.21")).toBe(once);
    const manifest = setManifestVersion(MANIFEST, "3.0.21");
    expect(setManifestVersion(manifest, "3.0.21")).toBe(manifest);
  });

  it("refuses a missing entry or a value that is not a version", () => {
    expect(() => setLockVersion(LOCK.replace("draggy-win", "other"), "3.0.21")).toThrow(/found 0/);
    expect(() => setManifestVersion("[dependencies]\nversion = \"1\"\n", "3.0.21")).toThrow(/found 0/);
    expect(() => setManifestVersion(MANIFEST, '3.0.21"\nevil = "1')).toThrow(/not a version/);
    expect(() => setLockVersion(LOCK, "")).toThrow(/not a version/);
  });

  it("changes one line in the app's real Cargo.toml and Cargo.lock", () => {
    const manifest = read("../../src-tauri/Cargo.toml");
    const lock = read("../../src-tauri/Cargo.lock");
    expect(changedLines(manifest, setManifestVersion(manifest, "9.9.9"))).toEqual(['version = "9.9.9"']);
    expect(changedLines(lock, setLockVersion(lock, "9.9.9"))).toEqual(['version = "9.9.9"']);
  });

  it("runs after every npm version in the release workflow", () => {
    const lines = read("../../../.github/workflows/release.yml").split("\n").map((line) => line.trim());
    const bumps = lines.flatMap((line, index) => (line.startsWith("npm version ") ? [index] : []));
    expect(bumps).toHaveLength(3);
    for (const index of bumps) expect(lines[index + 1]).toBe('node scripts/cargo-version.mjs "$VERSION"');
  });
});
