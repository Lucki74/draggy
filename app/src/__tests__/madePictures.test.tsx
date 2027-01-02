// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, waitFor } from "@testing-library/react";
import { Transcript } from "../chat/Transcript";
import { placedPictures } from "../chat/placedPictures";
import { defaultSettings } from "../app/settings";
import type { ChatSession, ImageStepInfo, Message, SearchStep } from "../types";

/** A picture made in a turn is on screen once the answer is finished: without a click, and once. */

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const drew = (file: string, info: Partial<ImageStepInfo> = {}): SearchStep => ({
  id: `step-${file}-${info.title ?? ""}`,
  type: "image",
  content: "a bicycle",
  isComplete: true,
  image: { prompt: "a bicycle", status: "done", filename: file, path: `/made/${file}`, location: "created", ...info },
});
const wrote = (content: string): SearchStep => ({ id: `text-${content}`, type: "text", content, isComplete: true });
const asked: Message = { id: "u1", role: "user", content: "Draw me a bicycle." };
const reply = (content: string, steps: SearchStep[], rest: Partial<Message> = {}): Message => ({ id: "a1", role: "assistant", content, steps, ...rest });

const ignore = () => {};
const show = (messages: Message[], chat: Partial<ChatSession> = {}) => (
  <Transcript
    chat={{ id: "c1", title: "", updatedAt: 0, isGenerating: false, messages, ...chat } as ChatSession}
    copiedIndex={null}
    settings={defaultSettings}
    onRegenerate={ignore}
    onSwitchVersion={ignore}
    onEditMessage={ignore}
    copyToClipboard={async () => {}}
    t={(key) => key}
  />
);

/** The page as a reader meets it: its words and its pictures in order. */
function seen() {
  return [...document.querySelectorAll(".markdown-body p, .img-inline img")]
    .map((node) => {
      if (node instanceof HTMLImageElement) return decodeURIComponent(node.src.split("/").pop()!);
      const words = node.cloneNode(true) as Element;
      for (const picture of words.querySelectorAll(".img-inline")) picture.remove();
      return words.textContent!.trim();
    })
    .filter(Boolean);
}
const after = (...messages: Message[]) => {
  render(show(messages));
  return seen();
};

describe("a picture the answer does not show", () => {
  it("is below the answer once it is finished, and not before", () => {
    const messages = [asked, reply("Here is your picture.", [drew("red.png", { title: "Red bicycle" })])];
    const { rerender } = render(show(messages, { isGenerating: true }));
    expect(seen()).not.toContain("red.png");
    rerender(show(messages));
    expect(seen()).toEqual(["Here is your picture.", "red.png"]);
    expect(document.querySelector(".img-inline")!.getAttribute("aria-label")).toContain("Red bicycle");
  });

  it("is named by what it shows when it has no title", () => {
    after(asked, reply("Here.", [drew("red.png")]));
    expect(document.querySelector(".img-inline")!.getAttribute("aria-label")).toMatch(/: a bicycle$/);
  });

  it("is there in every view", () => {
    for (const view of ["normal", "thinking", "verbose"] as const) {
      render(show([asked, reply("Here.", [drew("red.png")])], { view }));
      expect(seen()).toEqual(["Here.", "red.png"]);
      cleanup();
    }
  });

  it("is there when the mark names no picture of the chat or is only quoted as code", () => {
    expect(after(asked, reply("Here.\n\n{image}img_7|Bicycle{image}", [drew("red.png")]))).toEqual(["Here.", "red.png"]);
    cleanup();
    expect(after(asked, reply("Write `{image}img_1|Bicycle{image}` for it.", [drew("red.png")]))).toContain("red.png");
  });

  it("is there after a reply that was stopped or failed, with or without text", () => {
    const red = [drew("red.png")];
    expect(after(asked, reply("", red, { stopped: true }))).toEqual(["red.png"]);
    cleanup();
    expect(after(asked, reply("Here it", red, { stopped: true }))).toEqual(["Here it", "red.png"]);
    cleanup();
    expect(after(asked, reply("", red, { failed: true, error: "The model went away." }))).toContain("red.png");
  });

  it("is read from the project when it was saved there", async () => {
    vi.stubGlobal("draggy", { files: { read: async (_: string, path: string) => ({ success: true, dataUrl: `data:image/png;base64,/${path}` }) } });
    render(show([asked, reply("Here.", [drew("logo.png", { location: "project", workspaceId: "site", path: "logo.png" })])]));
    await waitFor(() => expect(seen()).toEqual(["Here.", "logo.png"]));
  });
});

describe("a picture the answer places", () => {
  it("stays where the model put it, and only there", () => {
    expect(after(asked, reply("Look:\n\n{image}img_1|Red{image}\n\nDo you like it?", [drew("red.png")]))).toEqual(["Look:", "red.png", "Do you like it?"]);
    cleanup();
    expect(after(asked, reply("Look:\n\n![Red](img_1)\n\nDo you like it?", [drew("red.png")]))).toEqual(["Look:", "red.png", "Do you like it?"]);
  });

  it("stays in text written before another step, which is not folded away then", () => {
    const steps = [drew("red.png"), wrote("The first:\n\n{image}img_1|Red{image}"), drew("blue.png")];
    expect(after(asked, reply("And a blue one.", steps))).toEqual(["The first:", "red.png", "And a blue one.", "blue.png"]);
  });

  it("leaves the others of several below, in the order they were made", () => {
    const steps = [drew("red.png"), drew("blue.png"), drew("green.png")];
    expect(after(asked, reply("The best:\n\n{image}img_2|Blue{image}\n\nThe rest:", steps))).toEqual(["The best:", "blue.png", "The rest:", "red.png", "green.png"]);
  });
});

it("a picture that failed or was stopped draws nothing below the answer", () => {
  const steps = [drew("a.png", { status: "error", error: "Out of memory", path: undefined }), drew("b.png", { status: "cancelled", path: undefined }), drew("red.png")];
  expect(after(asked, reply("The third one worked.", steps))).toEqual(["The third one worked.", "red.png"]);
});

describe("an edited picture", () => {
  it("is shown with its reply, and the one it started from stays with the reply before", () => {
    const again: Message = { id: "u2", role: "user", content: "Now blue." };
    const second = { ...reply("Now it is blue.", [drew("blue.png", { reference: "img_1" })]), id: "a2" };
    expect(after(asked, reply("Here.", [drew("red.png")]), again, second)).toEqual(["Here.", "red.png", "Now it is blue.", "blue.png"]);
  });

  it("saved over the first one is shown once", () => {
    const steps = [drew("red.png", { title: "First" }), drew("red.png", { title: "Second" })];
    expect(after(asked, reply("I made it brighter.", steps))).toEqual(["I made it brighter.", "red.png"]);
    cleanup();
    expect(after(asked, reply("Brighter:\n\n{image}img_1|First{image}", steps))).toEqual(["Brighter:", "red.png"]);
  });
});

it("an older version of a reply shows its own picture, placed or not", () => {
  for (const content of ["Here.", "Here.\n\n{image}img_1|Red{image}"]) {
    const older = { content, steps: [drew("red.png")] };
    expect(after(asked, reply("Another.", [drew("blue.png")], { versions: [older], currentVersionIndex: 0 }))).toEqual(["Here.", "red.png"]);
    cleanup();
  }
});

it("a picture counts as placed by its ID alone", () => {
  expect(placedPictures("{image}img_2|A [red] one{image}\n\n{image}IMG_3{image} ![x](https://example.com/img_4.png)")).toEqual(["img_2", "img_3"]);
});
