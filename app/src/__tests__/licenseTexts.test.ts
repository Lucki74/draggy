import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, it } from "vitest";

const APP = resolve(__dirname, "../..");

it("ships the license texts NOTICE points to on every system", () => {
  const named = readFileSync(resolve(APP, "../NOTICE"), "utf8").match(/licenses\/[\w.-]+\.txt/g) ?? [];
  const config = JSON.parse(readFileSync(resolve(APP, "src-tauri/tauri.conf.json"), "utf8")) as { bundle: { resources: Record<string, string> } };

  expect(config.bundle.resources["../licenses/"]).toBe("licenses/");
  expect(named).toEqual(expect.arrayContaining(["licenses/LGPL-2.1.txt", "licenses/LGPL-3.0.txt", "licenses/GPL-3.0.txt", "licenses/dav1d.txt"]));
  expect(named.filter((file) => !existsSync(resolve(APP, file)))).toEqual([]);
});
