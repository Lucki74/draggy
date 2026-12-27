// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { UserTurn } from "../chat/UserTurn";
import { translations } from "../translations";
import type { Attachment } from "../types";

/** A file sent with a message can be opened again from the message. */

afterEach(cleanup);

function sent(name: string, content: string, type = "") {
  const attachments: Attachment[] = [{ name, type, content }];
  render(<UserTurn msg={{ id: "u1", role: "user", content: "see this", attachments }} idx={0} text="see this" onSwitchVersion={vi.fn()} copiedIndex={null} copyToClipboard={vi.fn()} totalVersions={1} currentVersionIndex={0} t={(key) => translations.en[key]} />);
}

function openFile(name: string, content: string) {
  sent(name, content);
  const button = screen.getByRole("button", { name });
  button.focus();
  fireEvent.click(button);
  return within(screen.getByRole("dialog", { name }));
}

describe("an attached document", () => {
  it("opens with a click, closes with Escape, and gives the keyboard back to its name", () => {
    const dialog = openFile("contract.pdf", "Clause 1\nThe tenant pays monthly.\n\nClause 2");
    expect(dialog.getByRole("region", { name: "contract.pdf" }).textContent).toBe("Clause 1\nThe tenant pays monthly.\n\nClause 2");
    expect(dialog.getByText(translations.en.attachedTextOnly)).toBeTruthy();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "contract.pdf" }));
  });

  it("can be scrolled with the keyboard, whatever draws it", () => {
    for (const [name, text] of [["a.docx", "One"], ["a.xlsx", "--- Sheet: A ---\n1,2"], ["a.pptx", "--- Slide 1 ---\nHello"], ["a.csv", "1,2"], ["a.py", "x = 1"], ["a.log", "ready"], ["a.md", "# Hi"], ["a.html", "<p>Hi</p>"]]) {
      openFile(name, text);
      expect(screen.getByRole("dialog").querySelector('[tabindex="0"]'), name).not.toBeNull();
      cleanup();
    }
  });

  it("shows each sheet of a workbook as a table, with the columns a short title row doesn't have", () => {
    const dialog = openFile("budget.xlsx", "--- Sheet: Income ---\nBudget 2026\nMonth,Amount\nJan,1200\n--- Sheet: Costs ---\nRent,900");
    expect(dialog.getByRole("heading", { name: "Income" })).toBeTruthy();
    expect(dialog.getByRole("heading", { name: "Costs" })).toBeTruthy();
    expect(dialog.getAllByRole("table")).toHaveLength(2);
    expect(dialog.getByRole("cell", { name: "1200" })).toBeTruthy();
    expect(dialog.queryByText(/--- Sheet/)).toBeNull();
  });

  it("shows a deck slide by slide", () => {
    const dialog = openFile("talk.pptx", "--- Slide 1 ---\nWhy bees matter\n\n--- Slide 2 ---\nPollination\nHoney");
    expect(dialog.getAllByRole("heading", { level: 4 }).map((title) => title.textContent)).toEqual(["Why bees matter", "Pollination"]);
    expect(dialog.queryByText(/--- Slide/)).toBeNull();
  });

  it("shows a text file as it is and says nothing about lost layout", () => {
    const dialog = openFile("notes.txt", "milk\neggs");
    expect(dialog.getByRole("region").textContent).toBe("milk\neggs");
    expect(dialog.queryByText(translations.en.attachedTextOnly)).toBeNull();
  });

  it("says so when only the start is shown", () => {
    const dialog = openFile("long.txt", "a".repeat(300_000));
    expect(dialog.getByRole("region").textContent).toHaveLength(200 * 1024);
    expect(dialog.getByText(translations.en.previewTruncated)).toBeTruthy();
  });

  it("stays a plain name where its text isn't there, as on a phone", () => {
    sent("contract.pdf", "");
    expect(screen.getByText("contract.pdf")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "contract.pdf" })).toBeNull();
  });
});
