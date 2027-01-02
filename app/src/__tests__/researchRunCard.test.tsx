// @vitest-environment jsdom
import { afterEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import ReactMarkdown from "react-markdown";
import ResearchRunCard from "../chat/ResearchRunCard";
import ResearchResumeBanner from "../chat/ResearchResumeBanner";
import WorkBlock from "../chat/WorkBlock";
import { CitationContext } from "../chat/citationContext";
import { MARKDOWN_COMPONENTS, REHYPE_PLUGINS, REMARK_PLUGINS } from "../chat/markdown";
import { recordRead, recordReading, resumeRunSession } from "../research/session";
import type { ResearchRunView } from "../research/runView";
import { gatheringRun, installResearch } from "./helpers/researchSession";
import { FILL_EVENT } from "../chat/mentions";
import type { SearchStep } from "../types";

const t = (key: string) => key;

const view = (patch: Partial<ResearchRunView> = {}): ResearchRunView => ({
  id: "run1",
  depth: "standard",
  startedAt: Date.now() - 65_000,
  wallMs: 600_000,
  gathering: true,
  questions: [
    { text: "Speed", notes: 2 },
    { text: "Cost", notes: 0 },
  ],
  sources: [
    { id: "s1", url: "https://example.com/a", title: "Alpha page", site: "Example", published: "2026-05-01T10:00:00Z", status: "read" },
    { id: "s2", url: "https://other.org/b", title: "https://other.org/b", status: "reading" },
    { id: "s3", url: "https://blocked.net/c", title: "Gamma", status: "blocked" },
  ],
  notes: [{ id: "n1", sourceId: "s1", quote: "It is fast.", verified: true }],
  hosts: ["example.com", "other.org"],
  ...patch,
});

const openRun = () => fireEvent.click(screen.getByTestId("step-details-toggle"));

const runStep = (patch: Partial<SearchStep> = {}): SearchStep =>
  ({ id: "r", type: "research_run", content: "", isComplete: false, researchRun: view(), ...patch }) as SearchStep;

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("ResearchRunCard", () => {
  it("reads as one rail line with the questions and their sources inside", () => {
    render(<ResearchRunCard step={runStep()} t={t} />);
    expect(screen.getByText("researchRunLive")).toBeTruthy();
    expect(screen.getByText(/researchDepthStandard · 1:0\d \/ 10:00 · researchRunSourcesOne · researchRunNotes(One)? · researchRunFailed/)).toBeTruthy();
    // The coverage ticks under the line give way to the question list.
    expect(screen.getAllByText("Speed")).toHaveLength(1);
    expect(screen.queryByText("Alpha page")).toBeNull();
    openRun();
    expect(screen.getAllByText("Speed")).toHaveLength(1);
    expect(screen.getAllByText("researchRunNotes").length).toBeGreaterThan(0);
    expect(screen.getByText("Alpha page")).toBeTruthy();
    expect(screen.getByText("researchRunSourceList")).toBeTruthy();
    expect(screen.getByText("researchStatusReading")).toBeTruthy();
    expect(screen.getAllByText("researchStatusBlocked").length).toBeGreaterThan(0);
    // The hosts it contacted are not listed under the run.
    expect(screen.queryByText(/researchRunServices/)).toBeNull();
  });

  it("puts a source under the question its note answers", () => {
    const notes = [{ id: "n1", sourceId: "s1", quote: "q", subQuestion: 2 }];
    render(<ResearchRunCard step={runStep({ researchRun: view({ notes }) })} t={t} />);
    openRun();
    const rows = screen.getAllByText("Cost").map((label) => label.closest("[role=listitem]")!.textContent);
    expect(rows.some((text) => text?.includes("Alpha page"))).toBe(true);
  });

  it("offers Retry on a failed source", () => {
    const heard = vi.fn();
    window.addEventListener(FILL_EVENT, (event) => heard((event as CustomEvent<string>).detail));
    render(<ResearchRunCard step={runStep()} t={(key) => (key === "researchRetryPrompt" ? "Retry reading {url}" : key)} />);
    openRun();
    fireEvent.click(screen.getByRole("button", { name: "researchRetry" }));
    expect(heard).toHaveBeenCalledWith("Retry reading https://blocked.net/c");
  });

  it("folds once done in the normal view and sums up the run", () => {
    render(<ResearchRunCard step={runStep({ isComplete: true, researchRun: view({ endedAt: Date.now(), gathering: false }) })} t={t} />);
    expect(screen.getByText("researchRunDone")).toBeTruthy();
    expect(screen.getByRole("button", { name: /researchRunQuestions/ }).getAttribute("aria-expanded")).toBe("false");
  });

  it("opens a source through the external-link handler", () => {
    const open = vi.spyOn(window, "open").mockReturnValue(null);
    render(<ResearchRunCard step={runStep()} t={t} />);
    openRun();
    fireEvent.click(screen.getByText("Alpha page"));
    expect(open).toHaveBeenCalledWith("https://example.com/a", "_blank");
  });

  it("hides Stop once the run is finished", () => {
    render(<ResearchRunCard step={runStep({ isComplete: true, researchRun: view({ endedAt: Date.now(), gathering: false }) })} t={t} />);
    expect(screen.queryByRole("button", { name: /researchRunStop/ })).toBeNull();
  });

  it("lists the contradictions the model recorded", () => {
    const contradictions = [{ id: "c1", noteIds: ["n1", "n2"] as [string, string], summary: "They disagree on speed." }];
    render(<ResearchRunCard step={runStep({ researchRun: view({ contradictions }) })} t={t} />);
    // Counted on the line, and listed with what the notes disagree about inside.
    expect(screen.getByText(/researchRunNotesOne · researchRunFailed · researchContradictionsOne/)).toBeTruthy();
    openRun();
    expect(screen.getByText("They disagree on speed.")).toBeTruthy();
    expect(screen.getByText("n1 / n2")).toBeTruthy();
  });

  it("marks a source read from an open-access copy", () => {
    const sources = [{ id: "s1", url: "https://journal.example/a", title: "Paper", status: "read" as const, oaProvider: "arxiv", rescuedUrl: "https://arxiv.org/html/1" }];
    render(<ResearchRunCard step={runStep({ researchRun: view({ sources, notes: [] }) })} t={(key) => (key === "researchOaRescued" ? "Open access · {provider}" : key)} />);
    fireEvent.click(screen.getByRole("button", { name: /researchDepthStandard/ }));
    expect(screen.getByText("Open access · arxiv").getAttribute("title")).toBe("https://arxiv.org/html/1");
  });

  it("warns when a finished run kept no sourced notes", () => {
    const ended = { endedAt: Date.now(), gathering: false };
    render(<ResearchRunCard step={runStep({ isComplete: true, researchRun: view({ ...ended, notes: [] }) })} t={t} />);
    openRun();
    expect(screen.getByText("researchRunNoNotes")).toBeTruthy();
    cleanup();
    render(<ResearchRunCard step={runStep({ isComplete: true, researchRun: view(ended) })} t={t} />);
    openRun();
    expect(screen.queryByText("researchRunNoNotes")).toBeNull();
    cleanup();
    render(<ResearchRunCard step={runStep({ researchRun: view({ notes: [] }) })} t={t} />);
    openRun();
    expect(screen.queryByText("researchRunNoNotes")).toBeNull();
  });
});

describe("Stop", () => {
  it("asks the session to end gathering and redraws the block from its push", async () => {
    const research = installResearch();
    await gatheringRun(research, { question: "Q", subQuestions: ["A", "B"] }, "run9");
    const steps = new Map<string, SearchStep>();
    let next = 0;
    const ctx = {
      memo: new Map<string, unknown>(),
      newId: () => `id${++next}`,
      t,
      pushStep: (step: SearchStep) => steps.set(step.id, step),
      patchStep: (id: string, patch: Partial<SearchStep>) => steps.set(id, { ...steps.get(id)!, ...patch }),
      syncSteps: () => {},
    };
    await resumeRunSession(ctx as never, "run9");
    await recordReading(ctx as never, "https://example.com/a");
    await recordRead(ctx as never, { url: "https://example.com/a", title: "A", ok: true, text: "x" });
    const block = () => [...steps.values()].find((step) => step.type === "research_run")!;
    expect(block().researchRun?.sources[0].status).toBe("read");
    expect(block().researchRun?.hosts).toEqual(["example.com"]);

    render(<ResearchRunCard step={block()} t={t} />);
    fireEvent.click(screen.getByRole("button", { name: "researchRunStop" }));

    await waitFor(() => expect(block().researchRun?.gathering).toBe(false));
    expect(research.runs.get("run9")?.status).toBe("writing");
  });
});

describe("a run the Rust runtime's turn holds", () => {
  type Push = (update: { runId: string; status: string; run: ResearchRunView }) => void;
  const listen = () => {
    const pushes: { send?: Push } = {};
    window.draggy = { research: { onRunUpdated: (callback: Push) => ((pushes.send = callback), () => (pushes.send = undefined)) } } as never;
    onTestFinished(() => void delete (window as { draggy?: unknown }).draggy);
    return pushes;
  };
  const stop = () => screen.queryByRole("button", { name: "researchRunStop" });

  it("ignores a push for another run", async () => {
    const pushes = listen();
    render(<ResearchRunCard step={runStep()} t={t} />);
    await act(async () => pushes.send?.({ runId: "other", status: "writing", run: view({ id: "other", gathering: false }) }));
    expect(stop()).toBeTruthy();
  });

  it("keeps a pushed Stop through streamed copies of the same step, until the step changes", async () => {
    const pushes = listen();
    const step = runStep();
    const { rerender } = render(<ResearchRunCard step={step} t={t} />);
    await act(async () => pushes.send?.({ runId: "run1", status: "writing", run: view({ gathering: false }) }));
    expect(stop()).toBeNull();
    // Each streamed patch brings the step back as a new object with the same view.
    rerender(<ResearchRunCard step={JSON.parse(JSON.stringify(step)) as SearchStep} t={t} />);
    expect(stop()).toBeNull();
    const read = { id: "s4", url: "https://example.com/d", title: "Delta", status: "read" as const };
    rerender(<ResearchRunCard step={runStep({ researchRun: view({ sources: [...view().sources, read] }) })} t={t} />);
    expect(stop()).toBeTruthy();
  });
});

describe("resume banner", () => {
  it("names the interrupted question and offers Resume and Discard", () => {
    const onResume = vi.fn();
    const onDiscard = vi.fn();
    const run = { id: "r9", workspaceId: null, chatId: "c1", question: "Why?", depth: "quick" as const, status: "gathering" as const, startedAt: 0, endedAt: null, sourceCount: 1, noteCount: 0 };
    render(<ResearchResumeBanner run={run} onResume={onResume} onDiscard={onDiscard} t={(key) => (key === "researchInterruptedBanner" ? "Research on “{question}” was interrupted." : key)} />);
    expect(screen.getByText("Research on “Why?” was interrupted.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "researchResumeChat" }));
    fireEvent.click(screen.getByRole("button", { name: "researchDiscard" }));
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "researchDiscard" }));
    expect(onResume).toHaveBeenCalledTimes(1);
    expect(onDiscard).toHaveBeenCalledTimes(1);
  });
});

describe("failed read row", () => {
  const failed = { id: "f", type: "error", content: "Reading **https://example.com/x**", isComplete: true, retryUrl: "https://example.com/x" } as SearchStep;

  it("puts a retry line in the composer", () => {
    const heard = vi.fn();
    window.addEventListener(FILL_EVENT, (event) => heard((event as CustomEvent<string>).detail));
    render(<WorkBlock step={failed} t={(key) => (key === "researchRetryPrompt" ? "Retry reading {url}" : key)} />);
    fireEvent.click(screen.getByRole("button", { name: "researchRetry" }));
    expect(heard).toHaveBeenCalledWith("Retry reading https://example.com/x");
  });

  it("opens the page in the browser", () => {
    const open = vi.spyOn(window, "open").mockReturnValue(null);
    render(<WorkBlock step={failed} t={t} />);
    fireEvent.click(screen.getByRole("button", { name: "researchOpenInBrowser" }));
    expect(open).toHaveBeenCalledWith("https://example.com/x", "_blank");
  });
});

describe("citation chips", () => {
  const md = (text: string, run: ResearchRunView | null) =>
    render(
      <CitationContext.Provider value={run}>
        <ReactMarkdown remarkPlugins={REMARK_PLUGINS} rehypePlugins={REHYPE_PLUGINS} components={MARKDOWN_COMPONENTS}>
          {text}
        </ReactMarkdown>
      </CitationContext.Provider>,
    );

  it("turns a note id into a numbered chip with a hover card", () => {
    const open = vi.spyOn(window, "open").mockReturnValue(null);
    md("It is fast [n1].", view());
    const chip = screen.getByRole("button", { name: /Alpha page/ });
    expect(chip.textContent).toBe("1");
    expect(screen.queryByRole("tooltip")).toBeNull();
    fireEvent.mouseEnter(chip);
    const card = within(screen.getByRole("tooltip"));
    expect(card.getByText("It is fast.")).toBeTruthy();
    expect(card.getByText("Quote found on the page")).toBeTruthy();
    fireEvent.click(chip);
    expect(open).toHaveBeenCalledWith("https://example.com/a", "_blank");
    fireEvent.mouseLeave(chip);
    expect(screen.queryByRole("tooltip")).toBeNull();
  });

  it("draws the card outside the message row, which would cut it off", () => {
    const { container } = md("| House | Source |\n| --- | --- |\n| Old | Trial [n1] |", view());
    fireEvent.mouseEnter(screen.getByRole("button", { name: /Alpha page/ }));
    expect(container.contains(screen.getByRole("tooltip"))).toBe(false);
  });

  it("keeps the card inside the text column and below the mark, or above it at the window's end", () => {
    const { container } = md("It is fast [n1].", view());
    container.className = "markdown-body";
    const chip = screen.getByRole("button", { name: /Alpha page/ });
    let chipTop = 100;
    vi.spyOn(container, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 600, 2000));
    vi.spyOn(chip, "getBoundingClientRect").mockImplementation(() => new DOMRect(550, chipTop, 18, 18));
    vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(288);
    vi.spyOn(Element.prototype, "scrollHeight", "get").mockReturnValue(140);
    fireEvent.mouseEnter(chip);
    const card = screen.getByRole("tooltip");
    expect(parseFloat(card.style.left) + 288).toBeLessThanOrEqual(600);
    expect(parseFloat(card.style.top)).toBe(chipTop + 18 + 6);
    chipTop = window.innerHeight - 30;
    fireEvent(window, new Event("resize"));
    expect(parseFloat(card.style.top) + 140).toBe(chipTop - 6);
    chipTop = 200;
    fireEvent.scroll(document);
    expect(parseFloat(card.style.top)).toBe(chipTop + 18 + 6);
  });

  it("shows the card for the keyboard, tied to the mark", () => {
    md("It is fast [n1].", view());
    const chip = screen.getByRole("button", { name: /Alpha page/ });
    act(() => chip.focus());
    expect(chip.getAttribute("aria-describedby")).toBe(screen.getByRole("tooltip").id);
    act(() => chip.blur());
    expect(screen.queryByRole("tooltip")).toBeNull();
  });

  it("stays closed when the window comes back after a click, which focuses the mark again", () => {
    vi.spyOn(window, "open").mockReturnValue(null);
    md("It is fast [n1].", view());
    const chip = screen.getByRole("button", { name: /Alpha page/ });
    fireEvent.mouseEnter(chip);
    fireEvent.click(chip);
    fireEvent.mouseLeave(chip);
    // A browser gives a clicked button focus without :focus-visible; jsdom does not tell the two apart.
    vi.spyOn(chip, "matches").mockReturnValue(false);
    act(() => chip.focus());
    expect(document.activeElement).toBe(chip);
    expect(screen.queryByRole("tooltip")).toBeNull();
  });

  it("leaves markers alone without a run or for unknown ids", () => {
    md("Plain [n1] and [n9].", null);
    expect(screen.queryByRole("button")).toBeNull();
    expect(screen.getByText(/Plain \[n1\] and \[n9\]\./)).toBeTruthy();
    cleanup();
    md("Unknown [n9] and code `[n1]`.", view());
    expect(screen.queryByRole("button")).toBeNull();
  });
});
