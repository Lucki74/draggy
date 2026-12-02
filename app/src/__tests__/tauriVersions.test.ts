import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

// tauri build refuses to start when the tauri crate and @tauri-apps/api differ in major or minor version.
const read = (file: string) => readFileSync(path.resolve(import.meta.dirname, "../..", file), "utf8");
const minor = (version: string) => version.split(".").slice(0, 2).join(".");

describe("Tauri versions", () => {
  it("pairs the tauri crate with @tauri-apps/api on the same minor version", () => {
    const crate = read("src-tauri/Cargo.lock").match(/name = "tauri"\r?\nversion = "([^"]+)"/)?.[1] ?? "";
    const npm = JSON.parse(read("package-lock.json")).packages["node_modules/@tauri-apps/api"].version as string;
    expect(minor(npm)).toBe(minor(crate));
  });
});
