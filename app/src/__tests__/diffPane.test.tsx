// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import DiffPane from "../diff/DiffPane";
import { translations } from "../translations";
import type { GitChanges, GitChangesQuery, GitStatus } from "../types";

const t = (key: string) => translations.en[key] || key;

const MOCK_GIT_STATUS: GitStatus = {
  success: true,
  available: true,
  isRepo: true,
  branch: "main",
  detached: false,
  ahead: 2,
  behind: 1,
  files: [
    { path: "src/first.ts", kind: "modified", staged: false, unstaged: true },
    { path: "src/second.ts", kind: "added", staged: true, unstaged: false },
  ],
  counts: { modified: 1, added: 1, deleted: 0, renamed: 0, untracked: 0, conflicted: 0 },
};

const FIRST = `diff --git a/src/first.ts b/src/first.ts
--- a/src/first.ts
+++ b/src/first.ts
@@ -1,3 +1,4 @@
 export function first() {
-  return 1;
+  return 2;
+  return 3;
 }
`;

const SECOND = `diff --git a/src/second.ts b/src/second.ts
new file mode 100644
--- /dev/null
+++ b/src/second.ts
@@ -0,0 +1,1 @@
+export const second = 2;
`;

const COMMIT_DIFF = `diff --git a/README.md b/README.md
--- a/README.md
+++ b/README.md
@@ -1 +1 @@
-old
+new
`;

const CHANGES: GitChanges = {
  success: true,
  files: [
    { path: "src/first.ts", kind: "modified", added: 2, removed: 1, diff: FIRST },
    { path: "src/second.ts", kind: "untracked", added: 1, removed: 0, diff: SECOND },
  ],
};

const COMMIT_CHANGES: GitChanges = {
  success: true,
  files: [{ path: "README.md", kind: "modified", added: 1, removed: 1, diff: COMMIT_DIFF }],
};

const COMMITS = [
  { hash: "b".repeat(40), short: "bbbbbbb", author: "Ada", date: "today", subject: "Second commit", parents: ["a".repeat(40)], refs: [{ name: "main", kind: "head" }] },
  { hash: "a".repeat(40), short: "aaaaaaa", author: "Ada", date: "yesterday", subject: "First commit", parents: [], refs: [] },
];

let git: Record<string, ReturnType<typeof vi.fn>>;

async function renderPane(width = 600) {
  await act(async () => {
    render(<DiffPane workspaceId="w1" rootPath="/app" gitStatus={MOCK_GIT_STATUS} t={t} width={width} onOpenFile={vi.fn()} />);
  });
}

const fileRows = () => screen.getAllByTestId("review-file");

describe("DiffPane", () => {
  beforeEach(() => {
    git = {
      status: vi.fn().mockResolvedValue(MOCK_GIT_STATUS),
      changes: vi.fn(async (_id: string, query: GitChangesQuery) => (query.commit ? COMMIT_CHANGES : CHANGES)),
      log: vi.fn().mockResolvedValue({ success: true, commits: COMMITS }),
      branches: vi.fn().mockResolvedValue({ success: true, branches: [{ name: "main", current: true }, { name: "feature", current: false }] }),
      checkout: vi.fn().mockResolvedValue({ success: true }),
    };
    (window as unknown as Record<string, unknown>).draggy = { git };
  });

  afterEach(() => {
    cleanup();
    delete (window as unknown as Record<string, unknown>).draggy;
  });

  it("shows the branch, its distance and how many files changed", async () => {
    await renderPane();
    expect(screen.getByTitle("main").textContent).toContain("main");
    expect(screen.getByTitle(t("gitAhead")).textContent).toContain("2");
    expect(screen.getByTitle(t("gitBehind")).textContent).toContain("1");
    expect(screen.getByText(t("gitChangedFiles").replace("{count}", "2"))).toBeTruthy();
    expect(git.changes).toHaveBeenCalledWith("w1", { ignoreWhitespace: false });
  });

  it("lists each file with its counts and opens one at a time", async () => {
    await renderPane();
    const [first, second] = fileRows();
    expect(first.textContent).toContain("first.ts");
    expect(first.textContent).toContain("+2");
    expect(first.textContent).toContain("-1");
    expect(first.querySelector("[data-kind='added']")).toBeTruthy();
    expect(second.querySelector("[data-kind]")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: /second\.ts/ }));
    expect(fileRows()[1].querySelector("[data-kind='added']")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /first\.ts/ }));
    expect(fileRows()[0].querySelector("[data-kind]")).toBeNull();
  });

  it("splits a modified file but keeps a new file in one column", async () => {
    await renderPane(900);
    fireEvent.click(screen.getByRole("button", { name: t("more") }));
    fireEvent.click(screen.getByRole("menuitemcheckbox", { name: t("reviewSplit") }));
    fireEvent.click(screen.getByRole("button", { name: /second\.ts/ }));
    const [first, second] = fileRows();
    expect(first.querySelector("[data-kind]")).toBeNull();
    expect(first.textContent).toContain("return 1;");
    expect(second.querySelector("[data-kind='added']")).toBeTruthy();
  });

  it("offers split only when the pane is wide enough", async () => {
    await renderPane(500);
    fireEvent.click(screen.getByRole("button", { name: t("more") }));
    expect(screen.getByRole("menuitemcheckbox", { name: t("reviewSplit") }).getAttribute("aria-disabled")).toBe("true");
  });

  it("asks git to ignore whitespace and expands every file", async () => {
    await renderPane();
    fireEvent.click(screen.getByRole("button", { name: t("more") }));
    await act(async () => {
      fireEvent.click(screen.getByRole("menuitemcheckbox", { name: t("reviewHideWhitespace") }));
    });
    expect(git.changes).toHaveBeenLastCalledWith("w1", { ignoreWhitespace: true });

    fireEvent.click(screen.getByRole("button", { name: t("more") }));
    fireEvent.click(screen.getByRole("menuitem", { name: t("reviewExpandAll") }));
    for (const row of fileRows()) expect(row.querySelector("[data-kind]")).toBeTruthy();
  });

  it("filters the files by path", async () => {
    await renderPane();
    fireEvent.click(screen.getByRole("button", { name: t("search") }));
    fireEvent.change(screen.getByLabelText(t("reviewFilter")), { target: { value: "second" } });
    expect(fileRows()).toHaveLength(1);
    expect(fileRows()[0].textContent).toContain("second.ts");
  });

  it("keeps the Escape that closes the filter from stopping the answer", async () => {
    await renderPane();
    fireEvent.click(screen.getByRole("button", { name: t("search") }));
    const stop = vi.fn();
    document.addEventListener("keydown", stop);
    fireEvent.keyDown(screen.getByLabelText(t("reviewFilter")), { key: "Escape" });
    document.removeEventListener("keydown", stop);
    expect(stop).not.toHaveBeenCalled();
    expect(screen.queryByLabelText(t("reviewFilter"))).toBeNull();
  });

  it("draws every branch and shows a commit's files until going back", async () => {
    await renderPane();
    expect(git.log).toHaveBeenCalledWith("w1", 200, true);
    const graph = screen.getByTestId("git-graph");
    expect(graph.querySelectorAll("circle")).toHaveLength(2);

    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: /Second commit/ }));
    });
    expect(git.changes).toHaveBeenCalledWith("w1", { commit: "b".repeat(40), ignoreWhitespace: false });
    expect(fileRows()).toHaveLength(1);
    expect(fileRows()[0].textContent).toContain("README.md");

    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: t("reviewBack") }));
    });
    expect(fileRows()).toHaveLength(2);
  });

  /** A backend that lists `files` and gives a patch of `lines` new lines to whoever asks for one file. */
  const listOnly = (files: GitChanges["files"], lines: number) => {
    const text = Array.from({ length: lines }, (_, line) => `+line ${line}\n`).join("");
    git.changes.mockImplementation(async (_id: string, query: GitChangesQuery) => {
      if (!query.path) return { success: true, files };
      const diff = `diff --git a/${query.path} b/${query.path}\n--- a/${query.path}\n+++ b/${query.path}\n@@ -0,0 +1,${lines} @@\n${text}`;
      return { success: true, files: files?.filter((file) => file.path === query.path).map((file) => ({ ...file, diff })) };
    });
  };

  it("lists files that came without their text and reads one when it opens", async () => {
    listOnly(
      [
        { path: "a.txt", kind: "modified", added: 5, removed: 0 },
        { path: "new.txt", from: "old.txt", kind: "renamed", added: 5, removed: 0 },
      ],
      5,
    );
    await renderPane();
    expect(fileRows()).toHaveLength(2);
    expect(fileRows()[0].textContent).toContain("line 4");
    expect(git.changes).toHaveBeenCalledTimes(2);

    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: /new\.txt/ }));
    });
    expect(git.changes).toHaveBeenLastCalledWith("w1", { path: "new.txt", from: "old.txt", ignoreWhitespace: false });
    expect(fileRows()[1].textContent).toContain("line 4");
  });

  it("says a file is long, and shows all of it once asked", async () => {
    listOnly([{ path: "long.txt", kind: "modified", added: 5000, removed: 0 }], 5000);
    await renderPane();
    expect(git.changes).toHaveBeenCalledTimes(1);
    expect(fileRows()[0].textContent).toContain(t("reviewLongFile").replace("{count}", "5,000"));

    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: t("reviewShowLong") }));
    });
    expect(fileRows()[0].querySelectorAll("[data-kind='added']")).toHaveLength(5000);
  });

  it("builds only the lines and files near the view of a very large change", async () => {
    vi.stubGlobal("IntersectionObserver", class {
      private readonly tell: (entries: unknown[]) => void;
      constructor(tell: (entries: unknown[]) => void) {
        this.tell = tell;
      }
      // Only the first block of any run counts as in view.
      observe(target: Element) {
        if (target.previousElementSibling === null) this.tell([{ target, isIntersecting: true, rootBounds: null, boundingClientRect: { height: 0 } }]);
      }
      unobserve() {}
      disconnect() {}
    });
    const files = Array.from({ length: 3000 }, (_, at) => ({ path: `src/${at}.txt`, kind: "modified" as const, added: at === 0 ? 100_000 : 1, removed: 0 }));
    listOnly(files, 100_000);
    await renderPane();
    expect(screen.getByText(t("gitChangedFiles").replace("{count}", "3000"))).toBeTruthy();
    expect(fileRows()).toHaveLength(25);
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: t("reviewShowLong") }));
    });
    expect(fileRows()[0].querySelectorAll("[data-kind='added']")).toHaveLength(25);
    vi.unstubAllGlobals();
  });

  it("says so when a file's text cannot be read even by itself", async () => {
    git.changes.mockResolvedValue({ success: true, files: [{ path: "huge.txt", kind: "modified", added: 1, removed: 1 }] });
    await renderPane();
    expect(fileRows()[0].textContent).toContain(t("reviewTooLong"));
  });

  it("shows a change of permissions, and how many files were not counted or kept back", async () => {
    git.changes.mockResolvedValue({
      success: true,
      files: [{ path: "run.sh", kind: "modified", added: 0, removed: 0, modes: ["100644", "100755"], diff: "diff --git a/run.sh b/run.sh\n" }],
      uncounted: 9500,
      skipped: 2,
    });
    await renderPane();
    expect(fileRows()[0].textContent).toContain("100644 → 100755");
    expect(screen.getByText(t("reviewUncounted").replace("{count}", "9500"))).toBeTruthy();
    expect(screen.getByText(t("reviewSkipped").replace("{count}", "2"))).toBeTruthy();
  });

  it("does not call a project clean when its only change is kept back", async () => {
    git.changes.mockResolvedValue({ success: true, files: [], skipped: 1, uncounted: 0 });
    await renderPane();
    expect(screen.queryByText(t("gitClean"))).toBeNull();
    expect(screen.getByText(t("gitChangedFiles").replace("{count}", "1"))).toBeTruthy();
    expect(screen.getByText(t("reviewSkipped").replace("{count}", "1"))).toBeTruthy();
  });

  it("checks out a branch from the header menu", async () => {
    await renderPane();
    await act(async () => {
      fireEvent.click(screen.getByTitle("main"));
    });
    await act(async () => {
      fireEvent.click(screen.getByRole("menuitemradio", { name: "feature" }));
    });
    expect(git.checkout).toHaveBeenCalledWith("w1", "feature");
    expect(git.status).toHaveBeenCalled();
  });
});
