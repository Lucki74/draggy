// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import DiffPane from "../diff/DiffPane";
import { SplitDiffView } from "../diff/SplitDiffView";
import { UnifiedDiffView } from "../diff/UnifiedDiffView";
import { useDiffHighlight } from "../diff/diffHighlight";
import { parseDiff } from "../diff/diffParser";
import { translations } from "../translations";

// Both views call this hook once per render, so its calls count their renders.
vi.mock("../diff/diffHighlight", async (importOriginal) => {
  const original = await importOriginal<typeof import("../diff/diffHighlight")>();
  return { ...original, useDiffHighlight: vi.fn(original.useDiffHighlight) };
});

const viewRenders = vi.mocked(useDiffHighlight);
const t = (key: string) => translations.en[key] || key;

// Plain text, so no highlighter loads and adds a render of its own.
const diffTo = (value: string) => `diff --git a/notes.txt b/notes.txt
--- a/notes.txt
+++ b/notes.txt
@@ -1,2 +1,2 @@
 title
-old
+${value}
`;

const TWO_FILES = `${diffTo("new")}diff --git a/other.txt b/other.txt
--- a/other.txt
+++ b/other.txt
@@ -1 +1 @@
-before
+after
`;

/** The list the backend makes of a diff: each file with its own patch. */
const changesIn = (diff: string) =>
  diff.split(/^(?=diff --git )/m).map((patch) => {
    const [{ newPath: path, added, removed }] = parseDiff(patch);
    return { path, kind: "modified", added, removed, diff: patch };
  });

beforeEach(() => {
  viewRenders.mockClear();
});
afterEach(cleanup);

describe.each([
  ["UnifiedDiffView", UnifiedDiffView],
  ["SplitDiffView", SplitDiffView],
])("%s", (_name, View) => {
  it("draws code in colour at once when the highlighter is there already", async () => {
    const [code] = parseDiff(diffTo("const word = 1;").replaceAll("notes.txt", "notes.ts"));
    render(<View fileDiff={code} />);
    await waitFor(() => expect(document.querySelector("span[style]")).toBeTruthy());
    cleanup();
    viewRenders.mockClear();
    render(<View fileDiff={code} />);
    expect(document.querySelector("span[style]")).toBeTruthy();
    expect(viewRenders).toHaveBeenCalledTimes(1);
  });

  it("skips a parent render that keeps the same file diff", () => {
    const [fileDiff] = parseDiff(diffTo("new"));
    const parent = (tick: number) => (
      <section data-tick={tick}>
        <View fileDiff={fileDiff} />
      </section>
    );
    const { container, rerender } = render(parent(0));
    expect(viewRenders).toHaveBeenCalledTimes(1);

    rerender(parent(1));
    expect(container.querySelector("section")?.dataset.tick).toBe("1");
    expect(viewRenders).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("new");
  });

  it("shows a changed file diff at once", () => {
    const { container, rerender } = render(<View fileDiff={parseDiff(diffTo("new"))[0]} />);
    rerender(<View fileDiff={parseDiff(diffTo("newest"))[0]} />);
    expect(viewRenders).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("newest");
  });

  it("colours the code once the highlighter loads", async () => {
    const [fileDiff] = parseDiff(diffTo("const answer = 42;").replaceAll("notes.txt", "notes.ts"));
    const { container } = render(<View fileDiff={fileDiff} />);
    expect(container.querySelector("[style*='--syn-keyword']")).toBeNull();
    await vi.waitFor(() => expect(container.querySelector("[style*='--syn-keyword']")?.textContent).toBe("const"));
  });
});

describe("DiffPane", () => {
  let diff: string;

  beforeEach(() => {
    diff = TWO_FILES;
    const git = {
      changes: vi.fn(async () => ({ success: true, files: changesIn(diff) })),
      status: vi.fn().mockResolvedValue({ success: true, files: [] }),
      log: vi.fn().mockResolvedValue({ success: true, commits: [] }),
      branches: vi.fn().mockResolvedValue({ success: true, branches: [] }),
    };
    (window as unknown as Record<string, unknown>).draggy = { git };
  });

  afterEach(() => {
    delete (window as unknown as Record<string, unknown>).draggy;
  });

  // New callbacks every time, as the app shell passes them.
  const pane = () => <DiffPane workspaceId="w1" rootPath="/app" t={t} width={900} onOpenFile={() => {}} onSendMessage={() => {}} />;

  async function openPane() {
    const view = render(pane());
    await act(async () => {});
    return view;
  }

  const files = () => screen.getAllByTestId("review-file");
  const choose = (role: string, label: string) => {
    fireEvent.click(screen.getByRole("button", { name: t("more") }));
    fireEvent.click(screen.getByRole(role, { name: t(label) }));
  };

  it.each(["unified", "split"])("keeps an open %s diff while its parent renders", async (mode) => {
    const { rerender } = await openPane();
    if (mode === "split") choose("menuitemcheckbox", "reviewSplit");
    expect(files()[0].textContent).toContain("new");

    viewRenders.mockClear();
    rerender(pane());
    rerender(pane());
    expect(viewRenders).not.toHaveBeenCalled();
    expect(files()[0].textContent).toContain("new");
  });

  it("still follows collapse, expand, split and a refreshed diff", async () => {
    await openPane();
    const [first, second] = files();
    fireEvent.click(screen.getByRole("button", { name: /notes\.txt/ }));
    expect(first.textContent).not.toContain("title");
    choose("menuitem", "reviewExpandAll");
    expect(first.textContent).toContain("title");
    expect(second.textContent).toContain("after");

    expect(first.querySelector("[data-kind]")).toBeTruthy();
    choose("menuitemcheckbox", "reviewSplit");
    expect(first.querySelector("[data-kind]")).toBeNull();

    diff = diffTo("refreshed");
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: t("refresh") }));
    });
    expect(files()).toHaveLength(1);
    expect(files()[0].textContent).toContain("refreshed");
  });
});
