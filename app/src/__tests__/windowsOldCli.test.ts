// @vitest-environment node
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";

const read = (relative: string) => fs.readFileSync(path.resolve(import.meta.dirname, relative), "utf8");
const hooks = read("../../src-tauri/nsis/hooks.nsi");
const release = read("../../../.github/workflows/release.yml");
const code = (text: string) => text.split("\n").filter((line) => !line.trimStart().startsWith(";")).join("\n");
const count = (text: string, word: string) => text.split(word).length - 1;

function macro(name: string): string {
  const start = hooks.indexOf(`!macro ${name}\n`);
  expect(start, name).toBeGreaterThanOrEqual(0);
  return hooks.slice(start, hooks.indexOf("!macroend", start));
}

describe("the Windows installer without the draggy command", () => {
  it("has no command line choice left to offer", () => {
    for (const gone of ["/NOCLI", "--cli-path", "draggyCli", "DraggyCli", "WriteRegDWORD"]) {
      expect(hooks, gone).not.toContain(gone);
    }
    for (const gone of ["/NOCLI", "--cli-path"]) expect(release, gone).not.toContain(gone);
    const cleanup = code(macro("DRAGGY_REMOVE_OLD_CLI"));
    expect(count(code(hooks), "InstallCli"), "InstallCli outside the cleanup").toBe(count(cleanup, "InstallCli"));
  });

  it("no longer bundles or stages draggy.exe", () => {
    for (const config of ["tauri.conf.json", "tauri.linux.conf.json", "tauri.macos.conf.json"]) {
      expect(read(`../../src-tauri/${config}`), config).not.toContain("draggy.exe");
    }
    expect(read("../../scripts/stage-sidecars.ps1")).not.toContain("draggy");
  });

  it("cleans up after an install, an update and an uninstall", () => {
    expect(macro("NSIS_HOOK_POSTINSTALL")).toContain("!insertmacro DRAGGY_REMOVE_OLD_CLI");
    expect(macro("NSIS_HOOK_PREUNINSTALL")).toContain("!insertmacro DRAGGY_REMOVE_OLD_CLI");
    const cleanup = macro("DRAGGY_REMOVE_OLD_CLI");
    expect(cleanup).toContain(String.raw`Delete "$INSTDIR\bin\draggy.exe"`);
    expect(cleanup).toContain(String.raw`RMDir "$INSTDIR\bin"`);
    expect(cleanup).toContain(String.raw`t "DRAGGY_OLD_CLI_DIR", t "$INSTDIR\bin"`);
    expect(cleanup).toContain('DeleteRegValue HKCU "${MANUPRODUCTKEY}" "InstallCli"');
  });
});

// The hook's PowerShell command line as nsExec runs it, against a stand-in for HKCU\Environment.
const OPEN_KEY = "[Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment',$true)";
const FAKE_KEY =
  "(New-Module -AsCustomObject -ScriptBlock {" +
  "function GetValue($n,$d,$o){if($n -cne 'Path' -or $o -ne 'DoNotExpandEnvironmentNames'){throw 'read'};" +
  "if($env:FAKE_KIND -eq 'None'){return $null};$env:FAKE_PATH};" +
  "function GetValueKind($n){$env:FAKE_KIND};" +
  "function SetValue($n,$v,$t){[IO.File]::WriteAllText($env:FAKE_OUT,$n+[char]10+$t+[char]10+$v)};" +
  "Export-ModuleMember -Function *})";

function hookCommand(): { exe: string; args: string } {
  const line = macro("DRAGGY_REMOVE_OLD_CLI")
    .split("\n")
    .find((text) => text.includes("powershell.exe"));
  const match = line?.match(/^\s*nsExec::Exec `"\$SYSDIR\\(WindowsPowerShell\\v1\.0\\powershell\.exe)" (.*)`$/);
  if (!match) throw new Error(`the PowerShell line changed: ${line}`);
  const [, exe, escaped] = match;
  const args = escaped.replaceAll("$$", "$");
  expect(count(args, OPEN_KEY), "the key the hook opens").toBe(1);
  // NSIS strings stop at 1024 characters; $SYSDIR is System32 (WOW64 redirects file access later).
  expect(`"C:\\Windows\\System32\\${exe}" ${args}`.length).toBeLessThan(1024);
  return { exe, args: args.replace(OPEN_KEY, FAKE_KEY) };
}

const DIR = String.raw`C:\Users\Ann\AppData\Local\Draggy\bin`;
const seeds = Array.from({ length: 60 }, (_, index) => String.raw`%USERPROFILE%\tools\seed-${index}`);
const first = seeds.slice(0, 30).join(";");
const last = seeds.slice(30).join(";");

function cleanup(pathValue: string, kind = "ExpandString") {
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "draggy-old-cli-"));
  const out = path.join(scratch, "written");
  const { exe, args } = hookCommand();
  const run = spawnSync(path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", exe), [args], {
    windowsVerbatimArguments: true,
    encoding: "utf8",
    env: { ...process.env, DRAGGY_OLD_CLI_DIR: DIR, FAKE_PATH: pathValue, FAKE_KIND: kind, FAKE_OUT: out },
  });
  const written = fs.existsSync(out) ? fs.readFileSync(out, "utf8").split("\n") : null;
  fs.rmSync(scratch, { recursive: true, force: true });
  return {
    status: run.status,
    stderr: run.stderr,
    written: written && { name: written[0], kind: written[1], value: written.slice(2).join("\n") },
  };
}

describe.runIf(process.platform === "win32")("the hook's Path cleanup", () => {
  it("takes bin off a long expandable Path and keeps every other character and its type", () => {
    expect(`${first};${last}`.length).toBeGreaterThan(1024);
    for (const written of [DIR, DIR.toUpperCase(), `${DIR}\\`, `${DIR}/`, `"${DIR}"`, ` ${DIR} `]) {
      const result = cleanup(`${first};${written};${last}`);
      expect(result.status, `${written} ${result.stderr}`).toBe(2);
      expect(result.written, written).toEqual({ name: "Path", kind: "ExpandString", value: `${first};${last}` });
    }
  });

  it("drops every copy and keeps empty entries and a REG_SZ Path as they were", () => {
    const result = cleanup(String.raw`C:\a;;${DIR};%LOCALAPPDATA%\x;${DIR.toLowerCase()}`, "String");
    expect(result.status, result.stderr).toBe(2);
    expect(result.written).toEqual({ name: "Path", kind: "String", value: String.raw`C:\a;;%LOCALAPPDATA%\x` });
  });

  it("leaves a Path without bin, or no Path at all, unwritten", () => {
    for (const value of [`${first};${last}`, `${first};${DIR}2;${last}`, String.raw`C:\Users\Ann\AppData\Local\Draggy`]) {
      const result = cleanup(value);
      expect(result.status, `${value} ${result.stderr}`).toBe(0);
      expect(result.written, value).toBeNull();
    }
    const none = cleanup("unused", "None");
    expect(none.status, none.stderr).toBe(0);
    expect(none.written).toBeNull();
  });
});
