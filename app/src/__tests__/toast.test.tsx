// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { flushLogs } from "../logger";
import { Dialog } from "../ui/Dialog";
import { escapeIsFree, overlapsOverlay } from "../ui/overlays";
import { noticesOver } from "../ui/notices";
import { Toast } from "../ui/Toast";

afterEach(cleanup);

const placeOf = (title: string) => screen.getByText(title).closest<HTMLElement>("[data-toast-host]")!;

describe("Toast", () => {
  it("renders nothing when closed", () => {
    render(<Toast open={false} title="Notice" />);
    expect(screen.queryByText("Notice")).toBeNull();
  });

  it("renders title, description and triggers action", () => {
    const onAction = vi.fn();
    const onClose = vi.fn();
    render(
      <Toast
        open
        title="Saved"
        description="Changes preserved"
        action={{ label: "Undo", onClick: onAction }}
        onClose={onClose}
      />,
    );

    expect(screen.getByText("Saved")).toBeTruthy();
    expect(screen.getByText("Changes preserved")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Undo" }));
    expect(onAction).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("renders with alert role on danger tone", () => {
    render(<Toast open tone="danger" title="Failed" />);
    expect(screen.getByRole("alert")).toBeTruthy();
  });

  it("stacks all notices in one place, above a dialog", () => {
    render(
      <>
        <Toast open title="One" />
        <Toast open title="Two" />
      </>,
    );
    render(<Dialog open onClose={() => {}} title="Over it" closeLabel="Close" />);

    expect([...placeOf("One").children].map((notice) => notice.textContent)).toEqual(["One", "Two"]);
    const layer = (element: Element) => Number(/\bz-\[(\d+)\]/.exec(element.className)![1]);
    expect(layer(placeOf("One"))).toBeGreaterThan(layer(screen.getByRole("dialog").parentElement!));
  });

  it("stands at the top of the area it is given, as the same element, and then in the window again", () => {
    const column = (given: boolean) => (
      <>
        <Toast open title="One" />
        <div ref={given ? noticesOver : undefined} data-testid="column" />
      </>
    );
    const { rerender } = render(column(false));
    const notice = screen.getByRole("status");
    screen.getByTestId("column").getBoundingClientRect = () => new DOMRect(264, 40, 536, 800);

    rerender(column(true));
    const { left, width } = placeOf("One").style;
    expect([left, width]).toEqual(["264px", "536px"]);
    rerender(column(false));
    expect(placeOf("One").style).toHaveLength(0);
    expect(screen.getByRole("status")).toBe(notice);
  });

  it("leaves Escape to the running reply and makes the browser page step aside", () => {
    const { rerender } = render(<Toast open title="One" />);
    screen.getByRole("status").getBoundingClientRect = () => new DOMRect(300, 48, 400, 60);
    const page = (top: number) => ({ left: 0, top, right: 1000, bottom: 800 });

    expect(escapeIsFree(new KeyboardEvent("keydown", { key: "Escape" }))).toBe(true);
    expect(overlapsOverlay(page(100))).toBe(true);
    expect(overlapsOverlay(page(120))).toBe(false);
    rerender(<Toast open={false} title="One" />);
    expect(overlapsOverlay(page(100))).toBe(false);
  });

  describe("an error the user sees", () => {
    const sent: { level: string; message: string; correlationId?: string | null; data?: Record<string, unknown> }[] = [];
    const written: string[] = [];

    afterEach(() => {
      sent.length = 0;
      written.length = 0;
      delete (window as unknown as { draggy?: unknown }).draggy;
    });

    function bridge() {
      Object.assign(window, {
        draggy: {
          logBatch: (entries: typeof sent) => sent.push(...entries),
          appInfo: async () => ({ version: "9.9.9" }),
          readLogs: async (target: string) => (target === "app" ? "T INFO model /home/anna/models/a.gguf" : ""),
          scrubLogs: async (text: string) => text.replaceAll("/home/anna", "~"),
        },
      });
      Object.assign(navigator, { clipboard: { writeText: async (text: string) => void written.push(text) } });
      // Lines the tests above queued are not part of this one.
      flushLogs();
      sent.length = 0;
    }

    it("is logged once, with the text it showed and an id", () => {
      bridge();
      const { rerender } = render(<Toast open tone="danger" title="Could not save chats" />);
      rerender(<Toast open tone="danger" title="Could not save chats" />);
      flushLogs();

      const shown = sent.filter((entry) => entry.message === "error shown");
      expect(shown).toHaveLength(1);
      expect(shown[0]).toMatchObject({ level: "WARN", data: { surface: "toast", text: "Could not save chats" } });
      expect(shown[0].correlationId).toBeTruthy();
    });

    it("copies details that carry the same id as the log line", async () => {
      bridge();
      render(<Toast open tone="danger" title="Could not save chats" />);
      flushLogs();
      const id = sent.find((entry) => entry.message === "error shown")?.correlationId;

      fireEvent.click(screen.getByRole("button", { name: "Copy error details" }));
      await waitFor(() => expect(written).toHaveLength(1));

      expect(written[0]).toContain("Could not save chats");
      expect(written[0]).toContain(`id: ${id}`);
      expect(written[0]).toContain("version: 9.9.9");
    });

    it("copies them without the home folder, and without what could not be cleaned", async () => {
      bridge();
      render(<Toast open tone="danger" title="Could not open /home/anna/notes.txt" />);
      const copy = screen.getByRole("button", { name: "Copy error details" });

      fireEvent.click(copy);
      await waitFor(() => expect(written).toHaveLength(1));
      expect(written[0]).toContain("Could not open ~/notes.txt");
      expect(written[0]).toContain("model ~/models/a.gguf");
      expect(written[0]).not.toContain("anna");

      Object.assign(window.draggy!, { scrubLogs: async () => Promise.reject(new Error("closed")) });
      fireEvent.click(copy);
      await waitFor(() => expect(written).toHaveLength(2));
      expect(written[1]).toContain("scope: ");
      expect(written[1]).not.toContain("anna");
    });

    it("is not logged for a toast that is not an error", () => {
      bridge();
      render(<Toast open title="Saved" />);
      flushLogs();
      expect(sent.filter((entry) => entry.message === "error shown")).toHaveLength(0);
    });
  });
});
