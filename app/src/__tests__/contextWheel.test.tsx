// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import ContextWheel from "../chat/ContextWheel";
import { formatPercent, toneFor } from "../chat/contextView";
import { describeContextWindow, measureBreakdown } from "../agent/contextBreakdown";
import { translations } from "../translations";

/** The wheel beside the model picker, and the breakdown behind it. */

const t = (key: string) => translations.en[key] || key;

const view = (overrides: Partial<Parameters<typeof describeContextWindow>[0]> = {}) =>
  describeContextWindow({
    breakdown: measureBreakdown(
      { systemChars: 4000, toolChars: 2000, memoryChars: 800, skillChars: 0, summaryChars: 0 },
      27_600,
    ),
    draftTokens: 0,
    exact: true,
    windowTokens: 203_000,
    limitTokens: null,
    ...overrides,
  });

afterEach(cleanup);

const open = () => fireEvent.click(screen.getByRole("button", { name: /Context window/ }));

describe("the wheel", () => {
  it("says how full the window is without being opened", () => {
    render(<ContextWheel view={view()} t={t} />);

    expect(screen.getByRole("button", { name: "Context window: 27.6k / 203k (13.6%)" })).toBeTruthy();
  });

  it("fills its ring in proportion", () => {
    render(<ContextWheel view={view()} t={t} />);

    const ring = screen.getByTestId("context-wheel-fill");
    const circumference = Number(ring.getAttribute("stroke-dasharray"));
    const offset = Number(ring.getAttribute("stroke-dashoffset"));

    expect(1 - offset / circumference).toBeCloseTo(0.136, 2);
  });

  it("marks a figure estimated while a reply streams", () => {
    render(<ContextWheel view={view({ exact: false })} t={t} />);

    expect(screen.getByRole("button", { name: "Context window: ~27.6k / 203k (13.6%)" })).toBeTruthy();
  });

  it("claims nothing before anything has been counted", () => {
    render(<ContextWheel view={view({ breakdown: null })} t={t} />);

    expect(screen.getByRole("button", { name: "Context window: - / 203k" })).toBeTruthy();
  });

  it("spins instead while the conversation is being compacted", () => {
    render(<ContextWheel view={view()} t={t} compacting />);

    expect(screen.queryByTestId("context-wheel-fill")).toBeNull();
  });

  it("gets louder as the window fills", () => {
    expect(toneFor(50)).toBe("var(--text-main)");
    expect(toneFor(85)).toBe("#f59e0b");
    expect(toneFor(97)).toBe("#ef4444");
  });
});

describe("the breakdown", () => {
  it("opens to the total and a bar, with the parts folded away", () => {
    render(<ContextWheel view={view()} t={t} />);
    open();

    const panel = screen.getByRole("dialog");
    expect(panel.textContent).toContain("27.6k / 203k (13.6%)");
    expect(screen.queryByText(t("contextMessages"))).toBeNull();
  });

  it("lists what the window is spent on when expanded", () => {
    render(<ContextWheel view={view()} t={t} />);
    open();

    fireEvent.click(screen.getByRole("button", { expanded: false, name: /27\.6k/ }));

    for (const key of ["contextMessages", "contextSystem", "contextTools", "contextMemory", "contextFree"]) {
      expect(screen.getByText(t(key))).toBeTruthy();
    }
    expect(screen.queryByText(t("contextSkills"))).toBeNull();
  });

  it("keeps skills apart from tools, each with how many it holds", () => {
    const withSkills = view({
      breakdown: measureBreakdown(
        { systemChars: 4000, toolChars: 2000, memoryChars: 0, skillChars: 1200, summaryChars: 0 },
        27_600,
      ),
      details: { toolCount: 14, skillCount: 18, loadedSkills: [] },
    });

    render(<ContextWheel view={withSkills} t={t} />);
    open();
    fireEvent.click(screen.getByRole("button", { expanded: false, name: /27\.6k/ }));

    const rows = screen.getAllByRole("listitem").map((item) => item.textContent);
    expect(rows.find((text) => text?.startsWith("Tools"))).toMatch(/^Tools· 14/);
    expect(rows.find((text) => text?.startsWith("Skills"))).toMatch(/^Skills· 18/);
  });

  it("names each loaded skill with what it costs", () => {
    const loaded = view({
      breakdown: measureBreakdown(
        {
          systemChars: 4000,
          toolChars: 2000,
          memoryChars: 0,
          skillChars: 1200,
          summaryChars: 0,
          loadedSkillChars: 8000,
        },
        27_600,
      ),
      details: {
        toolCount: 14,
        skillCount: 18,
        loadedSkills: [
          { id: "docx", name: "docx", tokens: 1200 },
          { id: "pptx", name: "pptx", tokens: 800 },
        ],
      },
    });

    render(<ContextWheel view={loaded} t={t} />);
    open();

    // Seen before expanding, so a load never goes unnoticed.
    expect(screen.getByRole("dialog").textContent).toContain("Loaded skills: docx, pptx");

    fireEvent.click(screen.getByRole("button", { expanded: false, name: /27\.6k/ }));

    expect(screen.getByText("docx")).toBeTruthy();
    expect(screen.getByText("1.2k")).toBeTruthy();
    expect(screen.getByText("800")).toBeTruthy();
    expect(screen.getByRole("dialog").textContent).toContain("Loaded skills· 2");
  });

  it("still names loaded skills when nothing measured what they cost", () => {
    render(
      <ContextWheel
        view={view({ details: { toolCount: null, skillCount: null, loadedSkills: [{ id: "docx", name: "docx", tokens: null }] } })}
        t={t}
      />,
    );
    open();
    fireEvent.click(screen.getByRole("button", { expanded: false, name: /27\.6k/ }));

    expect(screen.getByText("docx")).toBeTruthy();
    expect(screen.getByRole("dialog").textContent).toContain("Loaded skills· 1");
  });

  it("says where automatic compaction happens", () => {
    render(<ContextWheel view={view()} t={t} />);
    open();

    expect(screen.getByText("Compacts automatically at 153k tokens")).toBeTruthy();
  });

  it("points to /compact-limit when the provider does not say how big the window is", () => {
    render(<ContextWheel view={view({ windowUnknown: true })} t={t} />);
    open();

    expect(screen.getByText(/set a limit with \/compact-limit/)).toBeTruthy();
    expect(screen.getByRole("dialog").textContent).not.toContain("Compacts");
  });

  it("says so when the point is the user's own limit", () => {
    render(<ContextWheel view={view({ limitTokens: 50_000 })} t={t} />);
    open();

    expect(screen.getByText("Compacts at your limit of 50k tokens")).toBeTruthy();
  });

  it("says why when a paid provider's cap sets the point", () => {
    render(<ContextWheel view={view({ paid: true })} t={t} />);
    open();

    expect(screen.getByText("Compacts at 64k tokens, since a paid provider bills every token sent")).toBeTruthy();
  });

  it("compacts on request and closes", async () => {
    const onCompact = vi.fn();
    render(<ContextWheel view={view()} t={t} onCompact={onCompact} />);
    open();

    await act(async () => {
      fireEvent.click(screen.getByText(t("compactNow")));
    });

    expect(onCompact).toHaveBeenCalledTimes(1);
    // Closing animates out, so the wheel's own state is what says it closed.
    expect(
      screen.getByLabelText("Context window: 27.6k / 203k (13.6%)").getAttribute("aria-expanded"),
    ).toBe("false");
  });

  it("offers no compact button when there is no conversation to fold", () => {
    render(<ContextWheel view={view()} t={t} />);
    open();

    expect(screen.queryByText(t("compactNow"))).toBeNull();
  });

  it("keeps a sliver of a percent visible", () => {
    expect(formatPercent(0.44)).toBe("0.4%");
    expect(formatPercent(13.6)).toBe("13.6%");
    expect(formatPercent(20)).toBe("20%");
    expect(formatPercent(140)).toBe("100%");
  });

  it("displays prompt breakdown rows rather than collapsing into messages when parts are present", () => {
    const liveParts = {
      systemChars: 4000,
      toolChars: 8000,
      memoryChars: 0,
      skillChars: 0,
      summaryChars: 0,
    };
    const liveView = describeContextWindow({
      breakdown: measureBreakdown(liveParts, 3000),
      draftTokens: 0,
      exact: false,
      windowTokens: 131_072,
      limitTokens: null,
    });
    render(<ContextWheel view={liveView} t={t} />);
    open();
    fireEvent.click(screen.getByRole("button", { expanded: false, name: /3k/ }));

    expect(screen.getByText(t("contextSystem"))).toBeTruthy();
    expect(screen.getByText(t("contextTools"))).toBeTruthy();
  });

  it("shows automatic compaction threshold calculated against 131k window", () => {
    const localView = describeContextWindow({
      breakdown: { messages: 1000, system: 500, tools: 500, memory: 0, skills: 0, loadedSkills: 0, summary: 0 },
      draftTokens: 0,
      exact: true,
      windowTokens: 131_072,
      limitTokens: null,
    });
    render(<ContextWheel view={localView} t={t} />);
    open();

    expect(screen.getByText(/98\.3k/)).toBeTruthy();
  });
});


describe("usage details", () => {
  it("opens the chat's usage and closes the breakdown", () => {
    const onOpenUsage = vi.fn();
    render(<ContextWheel view={view()} t={t} onOpenUsage={onOpenUsage} />);
    open();

    fireEvent.click(screen.getByRole("button", { name: t("usageDetails") }));

    expect(onOpenUsage).toHaveBeenCalledTimes(1);
  });

  it("is absent when nothing can show usage", () => {
    render(<ContextWheel view={view()} t={t} />);
    open();

    expect(screen.queryByRole("button", { name: t("usageDetails") })).toBeNull();
  });
});
