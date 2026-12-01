import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

// Only the Release workflow sets 3.0.N, inside CI; a local build that bumps these files must not reach main.
const BASE = "3.0.0";
const read = (file: string) => readFileSync(path.resolve(import.meta.dirname, "../..", file), "utf8");

describe("committed version", () => {
  it("stays at the base in every file a build could bump", () => {
    expect(JSON.parse(read("package.json")).version).toBe(BASE);
    const lock = JSON.parse(read("package-lock.json"));
    expect([lock.version, lock.packages[""].version]).toEqual([BASE, BASE]);
    expect(read("src-tauri/Cargo.toml")).toMatch(new RegExp(`^version = "${BASE}"`, "m"));
    expect(read("src-tauri/Cargo.lock")).toMatch(new RegExp(`name = "draggy-win"\\r?\\nversion = "${BASE}"`));
  });
});
