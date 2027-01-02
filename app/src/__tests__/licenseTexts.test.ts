import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, it } from "vitest";

const APP = resolve(__dirname, "../..");

it("ships the license texts NOTICE points to with the Linux packages", () => {
  const named = readFileSync(resolve(APP, "../NOTICE"), "utf8").match(/licenses\/[\w.-]+\.txt/g) ?? [];
  const linux = JSON.parse(readFileSync(resolve(APP, "src-tauri/tauri.linux.conf.json"), "utf8")) as { bundle: { resources: Record<string, string> } };

  expect(linux.bundle.resources["../licenses/"]).toBe("licenses/");
  expect(named).toContain("licenses/LGPL-2.1.txt");
  expect(named.filter((file) => !existsSync(resolve(APP, file)))).toEqual([]);
});
