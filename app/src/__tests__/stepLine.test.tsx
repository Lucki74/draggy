// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import WorkBlock from "../chat/WorkBlock";
import type { SearchStep } from "../types";

const keys = (key: string) => key;
const classes = (text: string) => screen.getByText(text).className.split(/\s+/);

afterEach(() => cleanup());

// jsdom has no layout engine, so these pin the classes the row's rule rests on; the widths were measured in Chromium and WebKit.
describe("a failed step's row", () => {
  it("never shrinks a short reason next to a long target, and wraps a long one inside half the row", () => {
    const path = "C:\\Users\\tester\\AppData\\Local\\Draggy\\browser\\chrome-for-testing\\chrome.exe";
    render(<WorkBlock step={{ id: "s", type: "error", isComplete: true, content: "Reading **report.docx**", filename: "report.docx", reason: path } as SearchStep} t={keys} />);
    expect(classes(path)).toEqual(expect.arrayContaining(["flex-none", "max-w-[50%]", "wrap-anywhere", "text-danger"]));
    expect(classes("report.docx")).toEqual(expect.arrayContaining(["min-w-0", "truncate"]));
  });

  it("keeps a failed subagent's tool count on one line at its full width", () => {
    const step = { id: "a", type: "subagent", content: "", isComplete: true, subagent: { task: "Scan", label: "", status: "failed", readOnly: false, toolCount: 12, steps: [] } };
    render(<WorkBlock step={step as SearchStep} t={keys} />);
    const count = classes("subagentToolCount · subagentCanEdit");
    expect(count).toContain("flex-none");
    expect(count).not.toContain("max-w-[50%]");
  });
});
