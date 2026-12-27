import { describe, expect, it } from "vitest";
import {
  baseName,
  breadcrumbs,
  foldersToReload,
  isInsideRoot,
  isNoise,
  joinPath,
  parentOf,
  partitionEntries,
  relativePath,
  sortEntries,
} from "../files/tree";
import type { DirectoryEntry } from "../types";

/** Paths for the explorer. The main process answers in whichever separator the platform uses, so
 * everything here has to read both without caring. */

const entry = (name: string, isDirectory = false): DirectoryEntry => ({
  name,
  path: `C:\\projects\\thing\\${name}`,
  isDirectory,
  size: 0,
  modified: 0,
});

describe("naming the parts of a path", () => {
  it("takes the last part, either way round", () => {
    expect(baseName("C:\\projects\\thing\\notes.md")).toBe("notes.md");
    expect(baseName("/home/someone/notes.md")).toBe("notes.md");
    expect(baseName("notes.md")).toBe("notes.md");
  });

  it("finds the folder something is in", () => {
    expect(parentOf("C:\\projects\\thing\\notes.md")).toBe("C:\\projects\\thing");
    expect(parentOf("/home/someone/notes.md")).toBe("/home/someone");
    expect(parentOf("notes.md")).toBe("");
  });

  it("joins with the separator the path already uses", () => {
    expect(joinPath("C:\\projects\\thing", "notes.md")).toBe(
      "C:\\projects\\thing\\notes.md",
    );
    expect(joinPath("/home/someone", "notes.md")).toBe("/home/someone/notes.md");
    expect(joinPath("C:\\projects\\thing\\", "notes.md")).toBe(
      "C:\\projects\\thing\\notes.md",
    );
  });

  it("has nothing to join onto when there is no folder", () => {
    expect(joinPath("", "notes.md")).toBe("notes.md");
  });
});

describe("what counts as inside the project", () => {
  const root = "C:\\projects\\thing";

  it("takes the folder itself and anything under it", () => {
    expect(isInsideRoot(root, root)).toBe(true);
    expect(isInsideRoot(root, "C:\\projects\\thing\\src\\App.tsx")).toBe(true);
  });

  it("reads a path the way the file system does", () => {
    expect(isInsideRoot(root, "c:/projects/thing/src")).toBe(true);
  });

  it("does not take a sibling whose name starts the same way", () => {
    expect(isInsideRoot(root, "C:\\projects\\thing-backup\\notes.md")).toBe(false);
  });
});

describe("the trail to a file", () => {
  const root = "C:\\projects\\thing";

  it("starts at the project, named after its folder", () => {
    const crumbs = breadcrumbs(root, "C:\\projects\\thing\\src\\App.tsx");

    expect(crumbs.map((crumb) => crumb.name)).toEqual(["thing", "src", "App.tsx"]);
  });

  it("gives every crumb a path of its own", () => {
    const crumbs = breadcrumbs(root, "C:\\projects\\thing\\src\\App.tsx");

    expect(crumbs[1].path).toBe("C:\\projects\\thing\\src");
    expect(crumbs[2].path).toBe("C:\\projects\\thing\\src\\App.tsx");
  });

  it("is just the project when that is all there is", () => {
    expect(breadcrumbs(root, root)).toEqual([{ name: "thing", path: root }]);
  });

  it("does not follow a path from somewhere else", () => {
    const crumbs = breadcrumbs(root, "C:\\elsewhere\\secrets.txt");

    expect(crumbs).toHaveLength(1);
    expect(crumbs[0].name).toBe("thing");
  });
});

describe("the order things are listed in", () => {
  it("puts folders first, then names, ignoring case", () => {
    const sorted = sortEntries([
      entry("zebra.md"),
      entry("src", true),
      entry("Alpha.md"),
      entry("docs", true),
    ]);

    expect(sorted.map((one) => one.name)).toEqual([
      "docs",
      "src",
      "Alpha.md",
      "zebra.md",
    ]);
  });
});

describe("what the tree folds away", () => {
  it("hides what a build made and what a dot hides", () => {
    expect(isNoise("node_modules")).toBe(true);
    expect(isNoise("dist")).toBe(true);
    expect(isNoise(".vscode")).toBe(true);
    expect(isNoise("src")).toBe(false);
    expect(isNoise("README.md")).toBe(false);
  });

  it("keeps the one dot folder people actually edit", () => {
    expect(isNoise(".github")).toBe(false);
  });

  it("splits a listing into what is shown and what is folded", () => {
    const { shown, folded } = partitionEntries([
      entry("src", true),
      entry("node_modules", true),
      entry("README.md"),
      entry(".env"),
    ]);

    expect(shown.map((one) => one.name)).toEqual(["src", "README.md"]);
    expect(folded.map((one) => one.name)).toEqual(["node_modules", ".env"]);
  });
});

describe("relativePath", () => {
  it("drops the verbatim prefix Windows adds to canonical paths", () => {
    expect(relativePath("C:\\work\\app", "\\\\?\\C:\\work\\app\\tests\\a.test.ts")).toBe("tests/a.test.ts");
    expect(relativePath("C:/work/app", "C:/elsewhere/b.ts")).toBe("C:/elsewhere/b.ts");
  });
});

describe("foldersToReload", () => {
  const roots = ["/p"];
  const open = ["/p", "/p/src", "/p/src/ui", "/p/docs"];

  it.each([
    ["a file, its folder", { path: "/p/src/a.ts" }, ["/p/src"]],
    ["a file in the project folder", { path: "/p/a.ts" }, ["/p"]],
    ["a file in a closed folder, nothing", { path: "/p/target/debug/a.o" }, []],
    ["a folder, its parent, itself and what is open below", { path: "/p/src" }, ["/p", "/p/src", "/p/src/ui"]],
    ["a move, both ends", { path: "/p/docs/a.ts", from: "/p/src/ui/a.ts" }, ["/p/src/ui", "/p/docs"]],
    ["the project folder, everything", { path: "/p/" }, open],
    ["no path, everything", {}, open],
    ["an empty path, everything", { path: "" }, open],
    ["a path outside the project, everything", { path: "/elsewhere/a.ts" }, open],
    ["a sibling whose name only starts the same, its parent", { path: "/p/src-old" }, ["/p"]],
  ])("reloads for %s", (_what, change, expected) => {
    expect(foldersToReload(open, roots, change)).toEqual(expected);
  });

  it.each([
    ["\\\\?\\C:\\Work\\app\\src\\a.ts"],
    ["C:\\Work\\app\\src\\a.ts"],
    ["c:/work/APP/src/a.ts"],
    ["C:/Work/app/src/newfolder/"],
  ])("matches %s however the open folders are written", (path) => {
    for (const src of ["C:\\Work\\app\\src", "\\\\?\\C:\\Work\\app\\src", "C:/Work/app/src/"]) {
      expect(foldersToReload(["C:\\Work\\app", src], ["C:\\Work\\app\\"], { path })).toEqual([src]);
    }
  });

  it("matches a network share with and without the verbatim prefix", () => {
    const src = "\\\\?\\UNC\\server\\share\\src";
    expect(foldersToReload(["\\\\server\\share", src], ["\\\\server\\share"], { path: "\\\\server\\share\\src\\a.ts" })).toEqual([src]);
  });

  it("matches the written and the real path of a linked project folder", () => {
    const linked = ["/link", "/real/src"];
    expect(foldersToReload(linked, ["/link", "/real"], { path: "/link/src/a.ts" })).toEqual(["/real/src"]);
    expect(foldersToReload(linked, ["/link", "/real"], { path: "/real/a.ts" })).toEqual(["/link"]);
  });
});
