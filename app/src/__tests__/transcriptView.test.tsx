// @vitest-environment jsdom
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { nextView, TranscriptViewContext, TranscriptViewRevisionContext, type TranscriptView } from "../chat/transcriptView";
import { ThinkingRow } from "../chat/ThinkingRow";
import ProcessFold from "../chat/ProcessFold";
import Rail, { type RailEntry } from "../chat/Rail";
import ResearchReadRow from "../chat/ResearchReadRow";
import WorkBlock from "../chat/WorkBlock";
import { Transcript } from "../chat/Transcript";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";
import type { ResearchRunView } from "../research/runView";
import type { ChatSession, SearchStep } from "../types";

afterEach(cleanup);

const t = (key: string) => translations.en[key] || key;

const thought: SearchStep = {
  id: "think",
  type: "thinking",
  content: "Weighing the two options",
  isComplete: true,
  thoughtTime: 3,
};

const inViewTree = (view: TranscriptView, node: React.ReactNode) => (
  <TranscriptViewContext.Provider value={view}>{node}</TranscriptViewContext.Provider>
);

describe("nextView", () => {
  it("steps through the three views and wraps", () => {
    expect(nextView("normal")).toBe("thinking");
    expect(nextView("thinking")).toBe("verbose");
    expect(nextView("verbose")).toBe("normal");
  });
});

/** A view switch reaches every turn already on screen, and a click lasts only until the view changes or is picked again. */
describe("switching the view", () => {
  beforeAll(() => {
    Element.prototype.scrollIntoView = vi.fn();
  });

  const diff = "diff --git a/notes.md b/notes.md\n--- a/notes.md\n+++ b/notes.md\n@@ -1 +1 @@\n-old\n+new\n";
  const work: SearchStep[] = [
    { id: "w-think", type: "thinking", content: "Look at the notes first", isComplete: true, thoughtTime: 2 },
    { id: "w-read", type: "reading", content: "notes.md", isComplete: true },
    { id: "w-edit", type: "edit_file", content: "Edited notes.md", isComplete: true, filepath: "/project/notes.md", filename: "notes.md", before: "old\n", after: "new\n" },
    { id: "w-run", type: "command", content: "npm test", isComplete: true, stdout: "all passed" },
    { id: "w-found", type: "results", content: "", isComplete: true, results: [{ url: "https://example.com/guide", title: "Guide", snippet: "" }] },
    { id: "w-git", type: "git", content: "git diff", isComplete: true, fileContent: diff },
    {
      id: "w-agent",
      type: "subagent",
      content: "",
      isComplete: true,
      subagent: { task: "Find the config keys", label: "Config scan", status: "done", readOnly: true, toolCount: 1, steps: [], summary: "Three keys found." },
    },
  ] as SearchStep[];
  const messages = [
    { id: "u1", role: "user", content: "Think it over." },
    { id: "a1", role: "assistant", content: "Here is my answer.", steps: [thought] },
    { id: "u2", role: "user", content: "Now fix the notes." },
    { id: "a2", role: "assistant", content: "Fixed.", steps: work },
  ];
  const transcriptIn = (view: TranscriptView) => (
    <Transcript
      chat={{ id: "c1", title: "Chat", isGenerating: false, view, messages } as unknown as ChatSession}
      copiedIndex={null}
      settings={defaultSettings}
      onRegenerate={vi.fn()}
      onSwitchVersion={vi.fn()}
      onEditMessage={vi.fn()}
      onApproval={vi.fn()}
      copyToClipboard={vi.fn()}
      t={t}
    />
  );
  // The first turn is a thought alone, which is its own line; the second folds under a summary.
  const workFold = () => screen.getAllByTestId("process-fold").at(-1)!;
  const foldToggle = () => within(workFold()).getAllByRole("button")[0];
  /** The tool rows of the second turn, after its thought. */
  const stepToggles = () => within(workFold()).getAllByTestId("step-details-toggle").slice(1);
  const stepStates = () => stepToggles().map((toggle) => toggle.getAttribute("aria-expanded"));
  const clickEveryStep = () => stepToggles().forEach((toggle) => fireEvent.click(toggle));
  const diffBox = () => screen.getByText(t("gitShowDiff")).closest("details")!;
  const thoughtRow = () => screen.getAllByTestId("step-details-toggle").find((toggle) => /Weighing|Thought for 3s/.test(toggle.textContent!))!;
  const thoughtOpen = () => thoughtRow().getAttribute("aria-expanded") === "true";

  it("updates finished turns at once and keeps clicks working after each switch", () => {
    const { rerender } = render(transcriptIn("normal"));
    expect(foldToggle().getAttribute("aria-expanded")).toBe("false");
    expect(thoughtOpen()).toBe(false);
    fireEvent.click(foldToggle());
    expect(stepStates()).toEqual(["false", "false", "false", "false", "false"]);
    clickEveryStep();
    fireEvent.click(screen.getByText(t("gitShowDiff")));
    expect(stepStates()).toEqual(["true", "true", "true", "true", "true"]);
    expect(diffBox().open).toBe(true);

    rerender(transcriptIn("thinking"));
    expect(foldToggle().getAttribute("aria-expanded")).toBe("true");
    expect(stepStates()).toEqual(["false", "false", "false", "false", "false"]);
    expect(screen.queryByText(t("gitShowDiff"))).toBeNull();
    expect(thoughtOpen()).toBe(true);
    fireEvent.click(thoughtRow());
    expect(thoughtOpen()).toBe(false);

    rerender(transcriptIn("verbose"));
    expect(foldToggle().getAttribute("aria-expanded")).toBe("true");
    expect(stepStates()).toEqual(["true", "true", "true", "true", "true"]);
    expect(diffBox().open).toBe(true);
    expect(thoughtOpen()).toBe(true);
    fireEvent.click(stepToggles()[0]);
    expect(stepStates()[0]).toBe("false");
    fireEvent.click(thoughtRow());
    expect(thoughtOpen()).toBe(false);

    rerender(transcriptIn("normal"));
    expect(foldToggle().getAttribute("aria-expanded")).toBe("false");
    expect(thoughtOpen()).toBe(false);

    rerender(transcriptIn("verbose"));
    expect(foldToggle().getAttribute("aria-expanded")).toBe("true");
    expect(stepStates()).toEqual(["true", "true", "true", "true", "true"]);
    expect(thoughtOpen()).toBe(true);
    fireEvent.click(foldToggle());
    expect(foldToggle().getAttribute("aria-expanded")).toBe("false");
  });

  const foldIn = (view: TranscriptView) => (
    <ProcessFold
      steps={work}
      entries={[
        { key: "w-read", state: "done", node: "Read notes.md" },
        { key: "w-run", state: "done", node: "Ran npm test" },
      ]}
      live={false}
      view={view} language="en"
      t={t}
    />
  );

  it("drops a click when the view picked is picked again", () => {
    const tree = (revision: number) => (
      <TranscriptViewContext.Provider value="thinking">
        <TranscriptViewRevisionContext.Provider value={revision}>
          {foldIn("thinking")}
          <ThinkingRow step={thought} isGenerating={false} t={t} />
        </TranscriptViewRevisionContext.Provider>
      </TranscriptViewContext.Provider>
    );
    const { rerender } = render(tree(0));
    fireEvent.click(foldToggle());
    fireEvent.click(thoughtRow());
    expect(foldToggle().getAttribute("aria-expanded")).toBe("false");
    expect(thoughtOpen()).toBe(false);

    rerender(tree(1));
    expect(foldToggle().getAttribute("aria-expanded")).toBe("true");
    expect(thoughtOpen()).toBe(true);
  });

  it("does not bring back a click when the view returns to the one it was made in", () => {
    const { rerender } = render(inViewTree("normal", foldIn("normal")));
    fireEvent.click(foldToggle());
    expect(foldToggle().getAttribute("aria-expanded")).toBe("true");
    rerender(inViewTree("verbose", foldIn("verbose")));
    rerender(inViewTree("normal", foldIn("normal")));
    expect(foldToggle().getAttribute("aria-expanded")).toBe("false");
  });

  it("opens reasoning still streaming that was folded by hand", () => {
    const row = <ThinkingRow step={{ ...thought, isComplete: false }} isGenerating t={t} />;
    const toggle = () => screen.getByTestId("step-details-toggle");
    const { rerender } = render(inViewTree("thinking", row));
    expect(toggle().getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(toggle());
    expect(toggle().getAttribute("aria-expanded")).toBe("false");
    rerender(inViewTree("verbose", row));
    expect(toggle().getAttribute("aria-expanded")).toBe("true");
  });

  it("folds a git diff opened by hand when the view changes", () => {
    const git = <WorkBlock step={work[5]} t={t} />;
    const { rerender } = render(inViewTree("thinking", git));
    fireEvent.click(screen.getByTestId("step-details-toggle"));
    fireEvent.click(screen.getByText(t("gitShowDiff")));
    expect(diffBox().open).toBe(true);
    rerender(inViewTree("normal", git));
    expect(screen.queryByText(t("gitShowDiff"))).toBeNull();
    rerender(inViewTree("verbose", git));
    expect(diffBox().open).toBe(true);
    fireEvent.click(screen.getByText(t("gitShowDiff")));
    expect(diffBox().open).toBe(false);
  });

  it("resets a research read row and opens it in Verbose", () => {
    const read = { id: "r-read", type: "reading", content: "", isComplete: true, retryUrl: "https://example.com/paper" } as SearchStep;
    const run = {
      sources: [{ id: "s1", url: "https://example.com/paper", title: "Paper", status: "read" }],
      notes: [{ id: "n1", sourceId: "s1", quote: "The answer is 42." }],
      questions: [],
    } as unknown as ResearchRunView;
    const row = (view: TranscriptView) => inViewTree(view, <ResearchReadRow step={read} run={run} t={t} />);
    const { rerender } = render(row("normal"));
    fireEvent.click(screen.getByTestId("step-details-toggle"));
    expect(screen.getByTestId("step-details-toggle").getAttribute("aria-expanded")).toBe("true");
    rerender(row("thinking"));
    expect(screen.getByTestId("step-details-toggle").getAttribute("aria-expanded")).toBe("false");
    rerender(row("verbose"));
    expect(screen.getByTestId("step-details-toggle").getAttribute("aria-expanded")).toBe("true");
  });

  it("opens a subagent run in Verbose and drops a click on the next switch", () => {
    const agent = <WorkBlock step={work[6]} t={t} />;
    const { rerender } = render(inViewTree("thinking", agent));
    expect(screen.getByTestId("step-details-toggle").getAttribute("aria-expanded")).toBe("false");
    rerender(inViewTree("verbose", agent));
    expect(screen.getByTestId("step-details-toggle").getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(screen.getByTestId("step-details-toggle"));
    expect(screen.getByTestId("step-details-toggle").getAttribute("aria-expanded")).toBe("false");
    rerender(inViewTree("normal", agent));
    rerender(inViewTree("verbose", agent));
    expect(screen.getByTestId("step-details-toggle").getAttribute("aria-expanded")).toBe("true");
  });

  it("hides the earlier steps again after the view changes", () => {
    const entries: RailEntry[] = ["one", "two", "three", "four", "five"].map((key) => ({ key, state: "done", node: key }));
    const rail = (view: TranscriptView) => inViewTree(view, <Rail entries={entries} focus={view === "normal"} t={t} />);
    const { rerender } = render(rail("normal"));
    fireEvent.click(screen.getByText("4 earlier steps"));
    expect(screen.queryByText("4 earlier steps")).toBeNull();
    rerender(rail("verbose"));
    rerender(rail("normal"));
    expect(screen.getByText("4 earlier steps")).toBeTruthy();
  });
});
