// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { updateDraft } from "../chat/composerDrafts";
import { useChatSession } from "../chat/useChatSession";
import { translations } from "../translations";
import type { AppSettings, ChatSession } from "../types";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";

afterEach(() => {
  cleanup();
  delete (window as { draggy?: unknown }).draggy;
});

describe("attachments after a send", () => {
  it("are handed over once and then cleared from the composer", () => {
    const onSendMessage = vi.fn();
    const clearAttachments = vi.fn();
    render(<ComposerPreview onSendMessage={onSendMessage} clearAttachments={clearAttachments} />);

    fireEvent.change(screen.getByRole("textbox"), { target: { value: "look at this" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    expect(onSendMessage).toHaveBeenCalledWith("look at this", [{ name: "screenshot.png", type: "image/png" }], undefined);
    expect(clearAttachments).toHaveBeenCalledTimes(1);
  });

  it("renders an image preview for image attachments instead of a chip on top of the text", () => {
    render(<ComposerPreview />);
    const img = screen.getByRole("img", { name: "screenshot.png" });
    const textbox = screen.getByRole("textbox");
    expect(img).toBeTruthy();
    expect(screen.getByRole("button", { name: "Remove" })).toBeTruthy();
    // Verify the image preview comes before the textbox in the DOM
    expect(img.compareDocumentPosition(textbox) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });
});

describe("a document that is too long to read whole", () => {
  // A draft keeps its files while the app runs, so the next test would find them.
  afterEach(() => updateDraft("draft_new_chat", () => ({ files: [] })));

  const attach = async (truncated: boolean) => {
    (window as { draggy?: unknown }).draggy = { readDocument: vi.fn(async () => ({ success: true, text: "the start", truncated })) };
    const { result } = renderHook(() =>
      useChatSession({
        model: "",
        chat: { id: "c", title: "", messages: [], updatedAt: 0 } as unknown as ChatSession,
        surface: "chat",
        settings: {} as AppSettings,
        skills: [],
        onNewChat: () => {},
        onOpenSettings: () => {},
        onPatchSettings: () => {},
        t: (key: string) => translations.en[key] ?? key,
      }),
    );
    await act(() => result.current.processFiles([new File(["%PDF"], "report.pdf", { type: "application/pdf" })]));
    return result.current;
  };

  it("is attached, and the user is told its end is missing", async () => {
    const { attachedFiles, fileErrors } = await attach(true);
    expect(attachedFiles.map((file) => file.content)).toEqual(["the start"]);
    expect(fileErrors).toEqual([`report.pdf - ${translations.en.documentCut}`]);
  });

  it("says nothing when it was read whole", async () => {
    const { attachedFiles, fileErrors } = await attach(false);
    expect(attachedFiles).toHaveLength(1);
    expect(fileErrors).toEqual([]);
  });
});

describe("the file picker", () => {
  const offered = () => {
    const { result } = renderHook(() =>
      useChatSession({
        model: "",
        chat: { id: "c", title: "", messages: [], updatedAt: 0 } as unknown as ChatSession,
        surface: "chat",
        settings: {} as AppSettings,
        skills: [],
        onNewChat: () => {},
        onOpenSettings: () => {},
        onPatchSettings: () => {},
        t: (key: string) => key,
      }),
    );
    return result.current.acceptAttribute.split(",");
  };
  afterEach(() => void vi.restoreAllMocks());

  it("offers the photos of an iPhone where the web view can read them, which is on a Mac", () => {
    expect(offered()).toEqual(expect.arrayContaining([".png", ".avif"]));
    expect(offered()).not.toContain(".heic");
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)");
    expect(offered()).toContain(".heic");
  });
});
