import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { describe, expect, it } from "vitest";
import { keyLabel, letterKey, modHeld, pressedKey, shortcutKey } from "../ui/shortcuts";

const key = (init: Partial<KeyboardEvent>) => ({ ctrlKey: false, metaKey: false, altKey: false, key: "", code: "", ...init });

describe("the app's modifier", () => {
  it("is Command alone on macOS, so Ctrl keeps the system's text keys", () => {
    expect(modHeld(key({ metaKey: true }), true)).toBe(true);
    expect(modHeld(key({ ctrlKey: true }), true)).toBe(false);
    expect(modHeld(key({ ctrlKey: true, metaKey: true }), true)).toBe(false);
  });

  it("is Ctrl or the Windows key on Windows and Linux, as before", () => {
    expect(modHeld(key({ ctrlKey: true }), false)).toBe(true);
    expect(modHeld(key({ metaKey: true }), false)).toBe(true);
    expect(modHeld(key({ ctrlKey: true, metaKey: true }), false)).toBe(true);
    expect(modHeld(key({}), false)).toBe(false);
  });
});

describe("the pressed key", () => {
  it("reads the letter under Option on macOS, where ⌥B types ∫", () => {
    expect(pressedKey(key({ metaKey: true, altKey: true, key: "∫", code: "KeyB" }), true)).toBe("b");
  });

  it("reads the typed key everywhere else, as before", () => {
    expect(pressedKey(key({ ctrlKey: true, altKey: true, key: "b", code: "KeyB" }), false)).toBe("b");
    expect(pressedKey(key({ ctrlKey: true, altKey: true, key: "∫", code: "KeyB" }), false)).toBe("∫");
    expect(pressedKey(key({ metaKey: true, key: "K", code: "KeyK" }), true)).toBe("k");
  });
});

describe("the key of a shortcut", () => {
  it.each([
    ["the letter typed", "K", "KeyK", "k"],
    ["the letter typed on AZERTY", "a", "KeyQ", "a"],
    ["its place on a Cyrillic layout", "л", "KeyK", "k"],
    ["its place on a Cyrillic layout with Shift", "З", "KeyP", "p"],
    ["the comma's place on a Cyrillic layout", "б", "Comma", ","],
    ["the sign Dvorak has on a letter's place", ",", "KeyW", ","],
    ["the space bar", " ", "Space", " "],
    ["a sign", "/", "Slash", "/"],
  ])("is %s", (_, typed, code, expected) => {
    expect(shortcutKey(key({ key: typed, code }))).toBe(expected);
  });

  it("is no letter for a sign on a letter's place", () => {
    expect(letterKey(key({ key: ";", code: "KeyZ" }))).toBe("");
  });
});

describe("shortcut labels", () => {
  it.each([
    ["Mod+K", "Ctrl+K", "⌘K"],
    ["Mod+Shift+P", "Ctrl+Shift+P", "⇧⌘P"],
    ["Mod+Alt+B", "Ctrl+Alt+B", "⌥⌘B"],
    ["Mod+Enter", "Ctrl+Enter", "⌘↩"],
    ["Mod+Shift+Enter", "Ctrl+Shift+Enter", "⇧⌘↩"],
    ["Mod+Shift+Space", "Ctrl+Shift+Space", "⇧⌘Space"],
    ["Mod+\\", "Ctrl+\\", "⌘\\"],
    ["Mod+,", "Ctrl+,", "⌘,"],
    ["Ctrl+Tab", "Ctrl+Tab", "⌃⇥"],
    ["Ctrl+Shift+Tab", "Ctrl+Shift+Tab", "⌃⇧⇥"],
    ["Enter", "Enter", "↩"],
    ["Del", "Del", "⌦"],
    ["F2", "F2", "F2"],
  ])("writes %s as %s on Windows and Linux and %s on macOS", (combo, others, mac) => {
    expect(keyLabel(combo, false)).toBe(others);
    expect(keyLabel(combo, true)).toBe(mac);
  });
});

/** Every file under app/src except tests, with its comments removed. */
function sourceFiles(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return name === "__tests__" ? [] : sourceFiles(path);
    return /\.tsx?$/.test(name) ? [path] : [];
  });
}

it("asks isTab for the Tab key everywhere, since Shift+Tab has no name on Linux", () => {
  const root = join(__dirname, "..");
  const comparing = sourceFiles(root).filter((path) => !path.endsWith(join("ui", "shortcuts.ts")) && /[=!]==? ["']Tab["']|case ["']Tab["']/.test(readFileSync(path, "utf8")));
  expect(comparing.map((path) => relative(root, path))).toEqual([]);
});

describe("shortcut text in the app", () => {
  it("comes from keyLabel, so a label cannot name another key than its handler reads", () => {
    const root = join(__dirname, "..");
    const written = sourceFiles(root)
      .filter((path) => !path.endsWith(join("ui", "shortcuts.ts")))
      .flatMap((path) =>
        readFileSync(path, "utf8")
          .replace(/\/\*[\s\S]*?\*\//g, (block) => block.replace(/[^\n]/g, ""))
          .split("\n")
          .map((line, index) => ({ where: `${relative(root, path)}:${index + 1}`, line: line.replace(/keyLabel\("[^"]*"\)|^\s*\/\/.*$|\s\/\/ .*$/g, "") }))
          .filter(({ line }) => /\b(Ctrl|Cmd)\+|⌘/.test(line))
          .map(({ where }) => where),
      );
    expect(written).toEqual([]);
  });
});
