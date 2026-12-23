// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { CrashNotice } from "../CrashNotice";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";
import { Toast } from "../ui/Toast";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

/** Notices and the composer's own controls stay out of each other's way. */

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
  vi.unstubAllGlobals();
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

  it("keeps the full height where there is room", () => {
    expect(typeLong(900)).toEqual(["200px", "auto"]);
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
