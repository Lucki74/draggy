// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import WorkBlock from "../chat/WorkBlock";
import type { SearchStep } from "../types";

const keys = (key: string) => key;

afterEach(() => cleanup());

describe("a failed step's row", () => {
  const firstLine = () => screen.getAllByRole("button")[0];

  it("puts the reason on a line of its own under the step's name", () => {
    const reason = "There is no /home/tester/projects/agentBrowserSettingsAndTheSetupCard.test.tsx.";
    render(<WorkBlock step={{ id: "s", type: "error", isComplete: true, content: "Reading **report.docx**", filename: "report.docx", reason } as SearchStep} t={keys} />);
    expect(firstLine().textContent).toContain("report.docx");
    expect(firstLine().textContent).not.toContain(reason);
    expect(screen.getByText(reason).closest("button")).toBeNull();
  });

  it("gives the step's toggle its reason as a description", () => {
    const target = "projects/bike-counter/reports/2026/quarterly/third-quarter/regional/north/report-final.docx";
    render(<WorkBlock step={{ id: "s", type: "error", isComplete: true, content: `Reading **${target}**`, filename: target, reason: "Not found." } as SearchStep} t={keys} />);
    const described = screen.getByTestId("step-details-toggle").getAttribute("aria-describedby");
    expect(described && document.getElementById(described)?.textContent).toBe("Not found.");
  });

  it("keeps a note that is not a reason on the first line", () => {
    render(<WorkBlock step={{ id: "c", type: "command", isComplete: true, content: "Ran `npm test` (exit 1)", failed: true } as SearchStep} t={keys} />);
    expect(firstLine().textContent).toContain("(exit 1)");
    expect(screen.getByText("(exit 1)").className).toContain("text-danger");
    cleanup();
    const step = { id: "a", type: "subagent", content: "", isComplete: true, subagent: { task: "Scan", label: "", status: "failed", readOnly: false, toolCount: 12, steps: [] } };
    render(<WorkBlock step={step as SearchStep} t={keys} />);
    expect(firstLine().textContent).toContain("subagentToolCount · subagentCanEdit");
  });
});

describe("a command that runs as administrator", () => {
  const step = { id: "a", type: "command", isComplete: false, content: "Running `id -u`", runId: "r", adminReason: "needs root" } as SearchStep;
  const words = (key: string) => (key === "adminReason" ? "The model says: “{reason}”" : key);

  it("says why in the model's words while the dialog is open", () => {
    render(<WorkBlock step={step} t={words} />);
    expect(screen.getByText(/The model says/).textContent).toBe("The model says: “needs root”");
  });

  it("cannot be sent to the background, as another command can", () => {
    render(<WorkBlock step={step} t={words} />);
    expect(screen.queryByText("sendToBackground")).toBeNull();
    cleanup();
    render(<WorkBlock step={{ ...step, adminReason: undefined }} t={words} />);
    expect(screen.getByText("sendToBackground")).toBeTruthy();
    expect(screen.queryByText(/The model says/)).toBeNull();
  });
});
