// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import LiveArgs from "../chat/LiveArgs";
import { AnswerAwaitedContext } from "../chat/askPlace";
import type { SearchStep } from "../types";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const t = (key: string) => key;
/** What the row opens to. */
const box = () => screen.getByTestId("step-box");
const open = () => fireEvent.click(screen.getByTestId("step-details-toggle"));

const call = (value: string, open: boolean, complete = false): SearchStep => ({
  id: "s1",
  type: "tool_call",
  content: "",
  isComplete: false,
  tool: "write_note",
  liveArgs: { entries: [{ key: "text", value, kind: "string", open }], invalid: false, complete },
});

describe("LiveArgs", () => {
  it("does not call a command running while the question before it waits", () => {
    const step: SearchStep = { ...call("npm run deploy", false, true), tool: "run_command" };
    const { rerender } = render(<AnswerAwaitedContext value={true}><LiveArgs step={step} t={t} /></AnswerAwaitedContext>);
    expect(screen.getByTestId("live-args").textContent).toBe("askInLinenpm run deploy");
    rerender(<AnswerAwaitedContext value={false}><LiveArgs step={step} t={t} /></AnswerAwaitedContext>);
    expect(screen.getByTestId("live-args").textContent).toBe("runningCommandnpm run deploy");
  });

  it("shows a short value on the line and a long one in the box under it", async () => {
    const long = "word ".repeat(60);
    render(<LiveArgs step={{ ...call("hi", false), liveArgs: { entries: [{ key: "a", value: "hi", kind: "string", open: false }, { key: "b", value: long, kind: "string", open: false }], invalid: false, complete: true } }} t={t} />);
    expect(screen.getByText("hi")).toBeTruthy();
    expect(screen.queryByTestId("step-box")).toBeNull();
    open();
    expect(box().textContent).toBe(long);
  });

  it("snaps to the whole text after the replay cap", async () => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame", "performance", "setTimeout"] });
    const long = "word ".repeat(2000);
    render(<LiveArgs step={call(long, true)} t={t} />);
    open();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(box().textContent!.length).toBeLessThan(long.length);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(700);
    });
    expect(box().textContent).toBe(long);
  });

  it("shows a page address as the site name with no grid or tail box", () => {
    const step: SearchStep = {
      ...call("", false),
      tool: "read_url",
      liveArgs: { entries: [{ key: "url", value: "https://www.reddit.com/r/x/comments/1", kind: "string", open: true }], invalid: false, complete: false },
    };
    render(<LiveArgs step={step} t={t} />);
    expect(screen.getByTestId("live-args").textContent).toBe("readingSitereddit.com");
    expect(screen.queryByTestId("step-details-toggle")).toBeNull();
    expect(document.querySelector("dl")).toBeNull();
  });

  it("renders markup as text", () => {
    render(<LiveArgs step={call("<img src=x onerror=alert(1)>", false, true)} t={t} />);
    expect(screen.getByText("<img src=x onerror=alert(1)>")).toBeTruthy();
    expect(document.querySelector("img")).toBeNull();
  });
});
