// @vitest-environment node
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";

const script = path.join(__dirname, "../../scripts/check.mjs");
const made: string[] = [];
afterEach(() => made.splice(0).forEach((dir) => fs.rmSync(dir, { recursive: true, force: true })));

/** Runs a copy of the script over a package whose three npm scripts are the given bodies. */
function check(steps: { typecheck: string; lint: string; test: string }, args: string[] = [], serialFlag = "") {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "check-"));
  made.push(root);
  fs.mkdirSync(path.join(root, "scripts"));
  fs.copyFileSync(script, path.join(root, "scripts/check.mjs"));
  const scripts: Record<string, string> = {};
  for (const [step, body] of Object.entries(steps)) {
    fs.writeFileSync(path.join(root, `${step}.cjs`), `const fs = require("node:fs");\n${body}\n`);
    scripts[step] = `node ${step}.cjs`;
  }
  fs.writeFileSync(path.join(root, "package.json"), JSON.stringify({ name: "stub", private: true, scripts }));
  const env = { ...process.env, DRAGGY_SERIAL_CHECK: serialFlag };
  const { status, stdout } = spawnSync(process.execPath, [path.join(root, "scripts/check.mjs"), ...args], { cwd: os.tmpdir(), env, encoding: "utf8" });
  return { status, lines: stdout.split(/\r?\n/).filter(Boolean).map((line) => line.replace(/\(\d+\.\d+s\)/, "(time)")) };
}

const passing = { typecheck: `console.log("types ok")`, lint: "", test: `console.log("tests ok")` };

describe("check.mjs", () => {
  it("runs the steps together and still prints each one whole and in order", () => {
    const waitForTest = `
      console.log("types start");
      const deadline = Date.now() + 10000;
      while (!fs.existsSync("test-ran")) if (Date.now() > deadline) process.exit(1);
      console.log("types end");`;
    const result = check({ ...passing, typecheck: waitForTest, test: `console.log("tests ok"); fs.writeFileSync("test-ran", "");` });
    expect(result).toEqual({
      status: 0,
      lines: ["Running typecheck, lint, test in parallel", "PASS typecheck (time)", "types start", "types end", "PASS lint (time)", "PASS test (time)", "tests ok", "Check passed"],
    });
  });

  it.each([
    { how: "--serial", args: ["--serial"], flag: "" },
    { how: "DRAGGY_SERIAL_CHECK=1", args: [], flag: "1" },
  ])("runs one step at a time with $how", ({ args, flag }) => {
    const alone = `
      fs.mkdirSync("busy");
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 300);
      fs.rmdirSync("busy");`;
    const result = check({ typecheck: alone, lint: alone, test: alone }, args, flag);
    expect(result).toEqual({
      status: 0,
      lines: ["Running typecheck, lint, test one after another", "PASS typecheck (time)", "PASS lint (time)", "PASS test (time)", "Check passed"],
    });
  });

  it.each(["typecheck", "lint", "test"])("fails when only %s fails, and prints its stderr under its name", (step) => {
    const { status, lines } = check({ ...passing, [step]: `console.error("broken"); process.exit(3);` });
    expect(status).toBe(1);
    expect(lines[lines.indexOf(`FAIL ${step} (time)`) + 1]).toBe("broken");
    expect(lines.filter((line) => line.startsWith("PASS"))).toHaveLength(2);
    expect(lines.at(-1)).toBe(`Check failed: ${step}`);
  });
});
