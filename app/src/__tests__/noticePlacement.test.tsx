// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { CrashNotice } from "../CrashNotice";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";
import { SegmentedControl } from "../ui/SegmentedControl";
import { Toast } from "../ui/Toast";
import ProcessFold from "../chat/ProcessFold";
import { translations } from "../translations";
import type { SearchStep } from "../types";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

/** Notices and the composer's own controls stay out of each other's way. */

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("the crash notice", () => {
  it("takes a row of its own instead of floating over the composer", async () => {
    installFakeDraggyApi();
    (window.draggy as unknown as Record<string, unknown>).diagnostics = { crashNotice: async () => ({ show: true }) };
    render(<CrashNotice t={(key) => key} onExport={() => {}} />);

    expect((await screen.findByRole("status")).className).not.toMatch(/\b(fixed|absolute)\b/);
  });
});

describe("a toast with a long path", () => {
  it("breaks the path instead of running over the edge", () => {
    render(<Toast open title={`Kept at /data/${"a".repeat(200)}`} />);

    expect(screen.getByText(/Kept at/).className).toContain("wrap-anywhere");
  });
});

describe("the composer in a short window", () => {
  const typeLong = (windowHeight: number) => {
    vi.stubGlobal("innerHeight", windowHeight);
    vi.spyOn(HTMLTextAreaElement.prototype, "scrollHeight", "get").mockReturnValue(600);
    render(<ComposerPreview />);
    const field = document.querySelector("textarea")!;
    fireEvent.change(field, { target: { value: "a\n".repeat(20) } });
    return [field.style.height, field.style.overflowY];
  };

  it("caps the text box so the send button stays in view", () => {
    expect(typeLong(480)).toEqual(["120px", "auto"]);
  });

  it("holds its place while the text box is measured, so the chat above does not jump", () => {
    const held: string[] = [];
    vi.spyOn(HTMLTextAreaElement.prototype, "scrollHeight", "get").mockImplementation(function (this: HTMLTextAreaElement) {
      held.push(this.parentElement!.style.minHeight);
      return 90;
    });
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(90);
    render(<ComposerPreview />);
    const field = document.querySelector("textarea")!;
    fireEvent.change(field, { target: { value: "one\ntwo" } });

    expect(new Set(held)).toEqual(new Set(["90px"]));
    expect(field.parentElement!.style.minHeight).toBe("");
  });

  it("keeps the full height where there is room", () => {
    expect(typeLong(900)).toEqual(["200px", "auto"]);
  });
});

describe("the list over the composer", () => {
  it("is no taller than the room above it", () => {
    const rect = (top: number) => ({ top, bottom: top, left: 0, right: 0, width: 0, height: 0 }) as DOMRect;
    vi.spyOn(HTMLElement.prototype, "offsetParent", "get").mockImplementation(function (this: HTMLElement) {
      return this.parentElement;
    });
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      return rect(this.hasAttribute("data-chat-screen") ? 40 : 238);
    });
    render(
      <div data-chat-screen>
        <ComposerPreview slashMatches={[{ id: "new", label: "newDiscussion" }]} />
      </div>,
    );

    expect(screen.getByRole("listbox").style.maxHeight).toBe("min(20rem, 182px)");
  });
});

describe("what the composer says is missing", () => {
  it("keeps /image in the box without an image model and leads to where to get one", () => {
    const onSendMessage = vi.fn();
    const onOpenSettings = vi.fn();
    render(<ComposerPreview imageReady={false} onSendMessage={onSendMessage} onOpenSettings={onOpenSettings} />);
    const field = document.querySelector("textarea")!;
    fireEvent.change(field, { target: { value: "/image a red fox" } });
    fireEvent.submit(field.form!);

    expect(onSendMessage).not.toHaveBeenCalled();
    expect(field.value).toBe("/image a red fox");
    expect(screen.getByText(/No image model is downloaded yet/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Open Models" }));
    expect(onOpenSettings).toHaveBeenCalledWith("models");

    fireEvent.change(field, { target: { value: "a red fox" } });
    expect(screen.queryByText(/No image model is downloaded yet/)).toBeNull();
  });

  it("sends /image as before with an image model", () => {
    const onSendMessage = vi.fn();
    render(<ComposerPreview onSendMessage={onSendMessage} />);
    const field = document.querySelector("textarea")!;
    fireEvent.change(field, { target: { value: "/image a red fox" } });
    fireEvent.submit(field.form!);
    expect(onSendMessage.mock.calls[0][0]).toBe("Generate an image: a red fox");
  });

  it("names a project folder that is gone", () => {
    render(<ComposerPreview workContext={{ folder: "notes", onShow: vi.fn(), missingFolder: "/work/notes" }} />);
    expect(screen.getByText(/cannot find the project folder \/work\/notes/)).toBeTruthy();
  });
});

describe("a choice with long names", () => {
  it("wraps inside its card", () => {
    render(<SegmentedControl ariaLabel="Level" value="a" onChange={() => {}} options={[{ value: "a", label: "Максимум" }]} />);
    const classes = screen.getByRole("radiogroup", { name: "Level" }).className;
    expect(classes).toContain("flex-wrap");
    expect(classes).toContain("max-w-full");
  });
});

describe("a turn stopped before it did anything", () => {
  const row = (step: Partial<SearchStep>) => {
    render(<ProcessFold steps={[{ id: "s1", content: "", isComplete: true, ...step } as SearchStep]} entries={[]} live={false} turnId="t1" view="normal" language="en" t={(key) => translations.en[key] ?? key} />);
    return screen.getByTestId("process-fold").querySelector("button")!.textContent;
  };

  it("says the call was declined when it was stopped at an approval", () => {
    expect(row({ type: "approval", answer: "no" })).toBe("Declined");
  });

  it("never shows a bare arrow", () => {
    expect(row({ type: "thinking" })).toBe("Thought for a moment");
  });
});

describe("the mode shortcut", () => {
  it("does nothing while the YOLO confirmation is open", () => {
    render(<ComposerPreview />);
    const press = () => fireEvent.keyDown(window, { key: "M", ctrlKey: true, shiftKey: true });
    press();
    fireEvent.click(screen.getByRole("menuitemradio", { name: /YOLO/ }));
    expect(screen.getByRole("dialog")).toBeTruthy();

    press();

    expect(screen.queryByRole("menuitemradio")).toBeNull();
  });
});
