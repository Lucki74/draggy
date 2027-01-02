// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, configure, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { defaultSettings } from "../app/settings";
import { AsksForCodeContext } from "../chat/asksForCode";
import AssistantTurn from "../chat/AssistantTurn";
import { copyAsMarkdown } from "../chat/copyMarkdown";
import { sanitizeHtml } from "../chat/htmlPreview";
import { MARKDOWN_COMPONENTS, REPLY_COMPONENTS } from "../chat/markdown";
import { SettledMarkdown } from "../chat/SettledMarkdown";
import StreamingMarkdown from "../chat/StreamingMarkdown";
import { Transcript } from "../chat/Transcript";
import { translations } from "../translations";
import type { ChatSession, Message, SearchStep } from "../types";

// A busy computer needs longer for a drawing than the second that a test waits.
configure({ asyncUtilTimeout: 10_000 });

/** HTML in a reply: drawn in a frame that runs nothing and loads nothing, with its code one click away. */

const en = translations.en;
const CARD = `<div style="padding: 20px; background: #f8fafc; color: #1e293b">\n  <h3>Hello</h3>\n  <a href="#">Click me</a>\n</div>`;
const fenced = (code: string, language = "html") => `Here it is:\n\n\`\`\`${language}\n${code}\n\`\`\``;

const show = (source: string, components = REPLY_COMPONENTS) => render(<SettledMarkdown source={source} components={components} />).container;
const frames = () => [...document.querySelectorAll("iframe")];
/** The page in the frame, read the way a browser reads it. */
const page = (at = 0) => new DOMParser().parseFromString(frames()[at].srcdoc, "text/html");
const code = () => [...document.querySelectorAll("[data-code] code")].map((element) => element.textContent);

beforeEach(() => vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} }));
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("an HTML block in a finished reply", () => {
  it("is drawn, and Code and Preview change between the two", () => {
    show(fenced(CARD));
    expect(frames()).toHaveLength(1);
    expect(page().querySelector("h3")?.textContent).toBe("Hello");
    expect(code()).toEqual([]);

    fireEvent.click(screen.getByRole("button", { name: en.htmlShowCode }));
    expect(frames()).toHaveLength(0);
    expect(code()).toEqual([CARD]);

    fireEvent.click(screen.getByRole("button", { name: en.preview }));
    expect(frames()).toHaveLength(1);
  });

  it("copies its code, drawn or not, and a copied selection holds the code and no page", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const root = show(fenced(CARD));
    fireEvent.click(screen.getByRole("button", { name: en.copyCode }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(CARD));

    getSelection()!.selectAllChildren(root);
    const copied = new Map<string, string>();
    const event = { clipboardData: { setData: (type: string, value: string) => copied.set(type, value) }, preventDefault: vi.fn() };
    copyAsMarkdown(event as never);
    expect(copied.get("text/plain")).toBe(fenced(CARD));
    expect(copied.get("text/html")).not.toMatch(/<iframe|srcdoc/);
    expect(copied.get("text/html")).toContain("&lt;h3&gt;Hello");
  });

  it("is a drawing too when it is an SVG, gradients and labels included", () => {
    show(fenced(`<svg viewBox="0 0 9 9"><defs><linearGradient id="g"><stop offset="0" stop-color="red"/></linearGradient></defs><g fill="url(#g)"><rect width="9" height="9"/></g><text x="1" y="2" text-anchor="middle">Q1</text></svg>`, "svg"));
    expect(page().querySelector("g")?.getAttribute("fill")).toBe("url(#g)");
    expect(page().querySelector("linearGradient stop")).toBeTruthy();
    expect(page().querySelector("text")?.textContent).toBe("Q1");
  });

  it("is drawn in the look of the app when it has none of its own", () => {
    for (const source of ["<table><tr><td>Monday</td></tr></table>\n<button>Done</button>", '<div class="calculator"><input class="display"><button class="key">7</button></div>']) {
      show(fenced(source));
      expect(page().querySelector("button"), source).toBeTruthy();
      cleanup();
    }
  });

  it("starts as code when there is nothing to see, with Preview beside it", () => {
    for (const source of ['<meta name="viewport" content="width=device-width">', "<style>p{color:red}</style>", '<canvas style="width:9px"></canvas><script>draw()</script>']) {
      show(fenced(source));
      expect(frames(), source).toHaveLength(0);
      expect(screen.getByRole("button", { name: en.preview })).toBeTruthy();
      cleanup();
    }
  });

  it("stays code in other languages, in files and release notes, and when it is very long", () => {
    show(fenced(CARD, "xml"));
    show(fenced(CARD), MARKDOWN_COMPONENTS as typeof REPLY_COMPONENTS);
    show(fenced(`<p style="color:red">${"x".repeat(200_001)}</p>`));
    expect(frames()).toHaveLength(0);
  });

  it("is drawn without its scripts where they may not run, and says that they are off", () => {
    for (const source of [`${CARD}<script>alert(1)</script>`, '<button style="color:red" onclick="go()">x</button>', '<a style="color:red" href="javascript:go()">x</a>']) {
      show(fenced(source));
      expect(screen.getByText(en.htmlScriptsOff)).toBeTruthy();
      expect(frames()[0].srcdoc).not.toMatch(/<script|onclick|javascript:/i);
      cleanup();
    }
    show(fenced(CARD));
    expect(screen.queryByText(en.htmlScriptsOff)).toBeNull();
  });

  it("keeps the style sheets of a page, in the head or before the first tag", () => {
    for (const source of ["<html><head><style>p{color:red}</style></head><body><p>x</p></body></html>", "<style>p{color:red}</style><p>x</p>"]) {
      show(fenced(source));
      expect([...page().querySelectorAll("style")].at(-1)?.textContent).toBe("p{color:red}");
      cleanup();
    }
  });

  it("keeps the style and class a page gives its body", () => {
    show(fenced('<!doctype html><html><head><style>.night{color:#fff}</style></head><body class="night" style="background:#111" onload="go()"><p>x</p></body></html>'));
    expect(page().body.className).toBe("night");
    expect(page().body.getAttribute("style")).toBe("background:#111");
    expect(page().body.hasAttribute("onload")).toBe(false);
  });

  it("keeps what a page gives its body inside the body tag, whatever is in it", () => {
    show(fenced('<body class="a><i title=x>" lang="en"><p style="color:red">x</p></body>'));
    expect(page().body.className).toBe("a><i title=x>");
    expect(page().body.lang).toBe("en");
    expect(page().querySelector("i")).toBeNull();
  });
});

describe("a whole reply with HTML", () => {
  const ignore = () => undefined;
  const turn = (isGenerating: boolean, isLast = true, placed = fenced(CARD)) => {
    const message: Message = { id: "a1", role: "assistant", content: `${placed}\n\nDone.` };
    const step = { id: "s1", type: "text" as const, content: placed, isComplete: true };
    return (
      <AssistantTurn msg={message} displayMsg={message} idx={1} text={message.content} steps={[step]} live={isLast} isGenerating={isGenerating}
        isLast={isLast} onRegenerate={ignore} onSwitchVersion={ignore} copiedIndex={null} copyToClipboard={ignore}
        settings={defaultSettings} totalVersions={1} currentVersionIndex={0} t={(key) => key} />
    );
  };

  it.each([false, true])("draws it in the text before a tool call and in the answer (still writing: %s)", (isGenerating) => {
    render(turn(isGenerating));
    expect(frames()).toHaveLength(2);
  });

  it("keeps the same frames when the next message is sent, so that what was set in them stays", () => {
    const { rerender } = render(turn(false));
    const before = [...frames()];
    rerender(turn(false, false));
    expect([...frames()]).toEqual(before);
    expect(before.every((frame) => frame.isConnected)).toBe(true);
  });

  it.each([
    ["a picture", "![House](media/house.jpg)", "house.jpg", "img"],
    ["a picture the chat numbered or drew", "{image}created/house.png|The house{image}", "house.png", "img"],
    ["a sound", '<audio controls src="song.mp3"></audio>', "song.mp3", "audio"],
  ])("keeps %s as it is when the next message is sent, and does not look for it again", async (_, placed, name, tag) => {
    const open = vi.fn(async () => ({ success: true, path: `/project/${name}`, address: `media/${name}`, bytes: 1 }));
    vi.stubGlobal("draggy", { media: { open } });
    const { rerender } = render(turn(false, true, placed));
    await waitFor(() => expect(document.querySelectorAll(tag)).toHaveLength(2));
    const before = [...document.querySelectorAll(tag)];
    const asked = open.mock.calls.length;
    rerender(turn(false, false, placed));
    expect([...document.querySelectorAll(tag)]).toEqual(before);
    expect(before.every((element) => element.isConnected)).toBe(true);
    expect(open).toHaveBeenCalledTimes(asked);
  });

  describe("when the answer ends", () => {
    const WHOLE = `Here it is:\n\n${fenced(CARD)}\n\nMove the slider.`;
    const step = (id: string, over: Partial<SearchStep>): SearchStep => ({ id, type: "text", content: "", isComplete: true, ...over });
    const thought = step("t1", { type: "thinking", content: "A card fits." });
    const tool = step("c1", { type: "tool_call", tool: "read_file", content: "read_file" });
    const at = (steps: SearchStep[], text: string, isGenerating: boolean, over: Partial<Message> = {}, isLast = true) => {
      const message: Message = { id: "a1", role: "assistant", content: text, steps, ...over };
      return (
        <AssistantTurn msg={message} displayMsg={message} idx={1} text={text} steps={steps} live={isLast} isGenerating={isGenerating}
          isLast={isLast} onRegenerate={ignore} onSwitchVersion={ignore} copiedIndex={null} copyToClipboard={ignore} onResume={ignore}
          settings={{ ...defaultSettings, showMetrics: true }} totalVersions={1} currentVersionIndex={0} t={(key) => key} />
      );
    };

    interface Ending {
      /** The steps in front of the text. */
      before?: SearchStep[];
      written?: string;
      /** The text once the model is done, when it isn't the one written. */
      text?: string;
      over?: Partial<Message>;
      drawings?: number;
    }
    const endings: [string, Ending][] = [
      ["with text after it", {}],
      ["with nothing after it", { written: fenced(CARD).trim() }],
      ["with blank lines at the start of what was written", { written: `\n\n${WHOLE}\n`, text: WHOLE }],
      ["without a fence", { written: `<style>p{color:red}</style>\n<div class="card"><p>Total</p></div>\n\nDone.` }],
      ["after thoughts", { before: [thought] }],
      ["after a tool", { before: [tool] }],
      ["after thoughts, a tool and more thoughts", { before: [thought, tool, { ...thought, id: "t2" }] }],
      ["after another drawing and a tool", { before: [step("s0", { content: WHOLE }), tool], drawings: 2 }],
      ["with two drawings", { written: `${WHOLE}\n\n${fenced(CARD)}\n\nDone.`, drawings: 2 }],
      ["with a file", { over: { attachments: [{ name: "a.pdf", type: "application/pdf" }] as Message["attachments"] } }],
      ["stopped", { over: { stopped: true } }],
      ["cut off", { over: { cut: true } }],
      ["failed", { over: { failed: true, error: "The model went away." } as Partial<Message> }],
      ["with the time it took", { over: { metrics: { totalMs: 1200, evalCount: 40 } as unknown as Message["metrics"] } }],
    ];

    it.each(endings)("keeps the same frame, never taken out: %s", (_, { before = [], written = WHOLE, text = written, over, drawings = 1 }) => {
      vi.stubGlobal("matchMedia", () => ({ matches: true, addEventListener: ignore, removeEventListener: ignore }));
      try {
        const { container, rerender } = render(at([...before, step("s1", { content: written, isComplete: false })], "", true));
        const drawn = [...container.querySelectorAll("iframe")];
        expect(drawn).toHaveLength(drawings);

        const changes = new MutationObserver(ignore);
        changes.observe(container, { childList: true, subtree: true });
        rerender(at(before, text, true));
        rerender(at(before, text, false, over));
        rerender(at(before, text, false, over, false));
        const taken = changes.takeRecords().flatMap((change) => [...change.removedNodes]);
        expect(taken.filter((node) => drawn.some((frame) => node.contains(frame)))).toEqual([]);
        expect([...container.querySelectorAll("iframe")]).toEqual(drawn);
      } finally {
        vi.unstubAllGlobals();
      }
    });

    describe("while the text is still coming in word by word", () => {
      const LONG = "One more sentence for it. ".repeat(900);
      it.each([
        ["one stopped in the middle of its page", `Here it is:\n\n\`\`\`html\n${CARD.slice(0, -20)}`, "", false],
        ["one of more than 20,000 characters", WHOLE, `${WHOLE}\n\n${LONG}The end.`, false],
        ["one in a window nobody sees", WHOLE, `${WHOLE}\n\nMore of it. The end.`, true],
      ])("is all there with the same frame once the next message is sent: %s", (_, written, rest, isHidden) => {
        const text = rest || written;
        const { container, rerender } = render(at([], written, false));
        const drawn = container.querySelector("iframe");
        expect(drawn).toBeTruthy();
        if (isHidden) {
          vi.stubGlobal("requestAnimationFrame", () => 0);
          vi.spyOn(document, "hidden", "get").mockReturnValue(true);
        }
        rerender(at([], text, true));
        rerender(at([], text, false, { stopped: true }));
        rerender(at([], text, false, { stopped: true }, false));
        vi.restoreAllMocks();
        expect(container.querySelector("iframe")).toBe(drawn);
        expect(container.querySelector(".ember-caret")).toBeNull();
        if (rest) expect(container.textContent).toContain("The end.");
      });
    });

    it("goes away when the answer is written anew", async () => {
      const { container, rerender } = render(at([], WHOLE, false));
      const old = container.querySelector("iframe");
      expect(old).toBeTruthy();
      rerender(at([], "", true));
      expect(container.querySelector("iframe")).toBeNull();
      rerender(at([], WHOLE.replace("Hello", "Again"), false));
      await waitFor(() => expect(page().querySelector("h3")?.textContent).toBe("Again"));
      expect(frames()).not.toContain(old);
      await waitFor(() => expect(document.body.textContent).toContain("Move the slider."));
    });

    it.each([["the last reply", true], ["an older one", false]])("is the one of the version that is shown, in %s", async (_, isLast) => {
      const { rerender } = render(at([], WHOLE, false, {}, isLast));
      for (const [text, title] of [[WHOLE.replace("Hello", "Second"), "Second"], [WHOLE, "Hello"]]) {
        rerender(at([], text, false, {}, isLast));
        await waitFor(() => expect(page().querySelector("h3")?.textContent).toBe(title));
        await waitFor(() => expect(frames()).toHaveLength(1));
      }
    });
  });

  it("keeps the same frame when a stopped reply is continued", () => {
    const stopped = `${fenced(CARD)}\n\nMove the`;
    const at = (steps: SearchStep[], text: string, isGenerating: boolean) => {
      const message: Message = { id: "a1", role: "assistant", content: text, steps, stopped: !isGenerating };
      return (
        <AssistantTurn msg={message} displayMsg={message} idx={1} text={text} steps={steps} live isGenerating={isGenerating}
          isLast onRegenerate={ignore} onSwitchVersion={ignore} copiedIndex={null} copyToClipboard={ignore}
          settings={defaultSettings} totalVersions={1} currentVersionIndex={0} t={(key) => key} />
      );
    };
    const { container, rerender } = render(at([], stopped, false));
    const frame = container.querySelector("iframe");
    expect(frame).toBeTruthy();
    const changes = new MutationObserver(ignore);
    changes.observe(container, { childList: true, subtree: true });
    for (const words of [" slider", " slider."]) rerender(at([{ id: "s2", type: "text", content: stopped + words, isComplete: false }], stopped, true));
    rerender(at([], `${stopped} slider.`, true));
    rerender(at([], `${stopped} slider.`, false));
    const taken = changes.takeRecords().flatMap((change) => [...change.removedNodes]);
    expect(taken.filter((node) => node.contains(frame))).toEqual([]);
    expect(container.querySelector("iframe")).toBe(frame);
  });

  it("draws it in an older reply too", () => {
    render(turn(false, false));
    expect(frames()).toHaveLength(2);
  });
});

describe("plain HTML in a chat", () => {
  it.each([
    ["is drawn", "Show my week as a table", 1],
    ["is code for someone who asked how to write it", "How do I make a table in HTML?", 0],
  ])("%s", (_, question, drawn) => {
    const ignore = async () => undefined;
    const messages = [{ id: "u1", role: "user", content: question }, { id: "a1", role: "assistant", content: fenced("<table><tr><td>Monday</td></tr></table>") }];
    const chat = { id: "c1", title: "Week", isGenerating: false, messages } as unknown as ChatSession;
    render(<Transcript chat={chat} copiedIndex={null} settings={defaultSettings} onRegenerate={ignore} onSwitchVersion={ignore} onEditMessage={ignore} copyToClipboard={ignore} t={(key) => key} />);
    expect(frames()).toHaveLength(drawn);
  });
});

describe("the frame of an HTML block", () => {
  it("may run no script, whatever the page holds", () => {
    show(fenced(`${CARD}<script>x()</script>`));
    expect(frames()[0].getAttribute("sandbox")).toBe("allow-same-origin");
    expect(frames()[0].hasAttribute("src")).toBe(false);
  });

  it("has a policy that lets in inline styles and pictures and nothing else", () => {
    show(fenced(CARD));
    const policy = page().querySelector('meta[http-equiv="Content-Security-Policy"]');
    expect(policy?.getAttribute("content")).toBe("default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; form-action 'none'; base-uri 'none'");
    // It has to come before everything it holds back.
    expect(frames()[0].srcdoc.indexOf("Content-Security-Policy")).toBeLessThan(frames()[0].srcdoc.indexOf("<style"));
  });

  const OUT = "https://outside.example/a";
  it.each([
    ["links", `<a style="color:red" href="${OUT}" target="_blank" ping="${OUT}">x</a><svg><a href="${OUT}" xlink:href="${OUT}"><rect/></a></svg><map><area href="${OUT}"></map>`],
    ["forms", `<form style="color:red" action="${OUT}"><button formaction="${OUT}">x</button><input type="image" src="${OUT}"></form>`],
    ["page rules", `<meta http-equiv="refresh" content="0;url=${OUT}"><base href="${OUT}"><p style="color:red">x</p>`],
    ["link tags", `<link rel="preconnect" href="${OUT}"><link rel="stylesheet" href="${OUT}"><p style="color:red">x</p>`],
    ["frames", `<iframe src="${OUT}" srcdoc="<img src='${OUT}'>"></iframe><object data="${OUT}"></object><embed src="${OUT}"><p style="color:red">x</p>`],
    ["pictures and media", `<img style="color:red" src="${OUT}" srcset="${OUT} 2x"><video src="${OUT}" poster="${OUT}"></video><table background="${OUT}"></table>`],
    ["CSS", `<style>@import "${OUT}";@font-face{font-family:a;src:url(${OUT})}p{background:image-set("${OUT}" 1x)}</style><p style="background:url(${OUT})">x</p>`],
    ["an SVG", `<svg><image href="${OUT}"/><use href="${OUT}#a"/><filter><feImage href="${OUT}"/></filter><rect fill="url(${OUT}#a)"/></svg>`],
    ["a stolen caret", `<input style="color:red" autofocus tabindex="1" value="x">`],
    ["the app's own hooks", `<div style="color:red" data-tauri-drag-region contenteditable>x</div>`],
  ])("gets %s without anything that loads, leaves or takes the keyboard", (_, source) => {
    show(fenced(source));
    const drawn = page();
    for (const element of drawn.body.querySelectorAll("*")) {
      for (const { name } of element.attributes) {
        expect(name).not.toMatch(/^(href|xlink:href|action|formaction|ping|srcset|poster|background|autofocus|tabindex|contenteditable|data-tauri.*|on.*)$/);
      }
    }
    expect(drawn.querySelector("link, base, iframe, object, embed, video, audio, area, script, meta[http-equiv=refresh]")).toBeNull();
    expect(frames()[0].srcdoc).not.toMatch(/(?:url\(|@import|src=)[^>;]*outside\.example/);
  });

  it("holds no name the app would trip over when it measures and colours the page", () => {
    const names = ["getElementById", "defaultView", "createTreeWalker", "body", "attributes", "parentElement", "closest", "getClientRects"];
    const parts = names.map((name) => `<img name="${name}"><form style="color:red"><input name="${name}"><input id="${name}"></form>`);
    show(fenced(`${parts.join("")}<input type="radio" name="tab" id="first"><label for="first">One</label>`));
    const named = [...page().querySelectorAll("[name], [id]")].filter((element) => element.id !== "draggy-look");
    expect(named.map((element) => [element.getAttribute("name"), element.id])).toEqual([["tab", "first"]]);
  });

  it("follows the text size of the settings, also when it changes", async () => {
    document.documentElement.style.fontSize = "20px";
    show(fenced(CARD));
    expect(frames()[0].srcdoc).toContain("--rem:20px");
    // jsdom leaves the frame empty, so the sheet of the page is put there by hand.
    frames()[0].contentDocument!.body.innerHTML = '<style id="draggy-look"></style>';
    await act(async () => void fireEvent.load(frames()[0]));
    await act(async () => void (document.documentElement.style.fontSize = "12px"));
    expect(frames()[0].contentDocument!.getElementById("draggy-look")!.textContent).toContain("--rem:12px");
    document.documentElement.removeAttribute("style");
  });

  it("leaves the paper to a page with a background of its own, so that it colours all of the frame", async () => {
    const paper = async (background: string) => {
      const { body } = frames()[0].contentDocument!;
      body.innerHTML = '<style id="draggy-look"></style>';
      body.style.background = background;
      await act(async () => void fireEvent.load(frames()[0]));
      return !frames()[0].contentDocument!.getElementById("draggy-look")!.textContent!.includes(":where(html){background:none}");
    };
    show(fenced(CARD));
    expect(await paper("none")).toBe(true);
    expect(await paper("rgb(238, 242, 255)")).toBe(false);
  });

  it("keeps the parts and names a drawing is styled by, and leaves the same HTML in a file as plain as it was", () => {
    const source = `<fieldset data-kind="a" style="padding:1px"><legend>Size</legend><meter min="0" max="9" value="4"></meter><x-card role="note">one</x-card></fieldset><svg><mask id="m"><rect/></mask><marker id="tip"/><path mask="url(#m)" marker-end="url(#tip)" d="M0 0"/><path mask="url(https://outside.example/a#m)" d="M1 1"/></svg>`;
    show(fenced(source));
    const { body } = page();
    expect(body.querySelector("fieldset[data-kind=a] legend")?.textContent).toBe("Size");
    expect(body.querySelector("meter")?.getAttribute("max")).toBe("9");
    expect(body.querySelector("x-card[role=note]")?.textContent).toBe("one");
    expect(body.querySelector("path")?.getAttribute("marker-end")).toBe("url(#tip)");
    expect(body.querySelectorAll("path")[1].hasAttribute("mask")).toBe(false);
    expect(sanitizeHtml(source)).not.toMatch(/fieldset|meter|x-card|data-kind|role=|mask|marker/);
  });

  it("gives a page with a light background light fields in a dark app, and a dark one dark fields in a light app", async () => {
    const scheme = async (background: string) => {
      const { body } = frames()[0].contentDocument!;
      body.innerHTML = '<style id="draggy-look"></style><input>';
      body.style.background = background;
      await act(async () => void fireEvent.load(frames()[0]));
      return /color-scheme:(\w+)/.exec(frames()[0].contentDocument!.getElementById("draggy-look")!.textContent!)?.[1];
    };
    show(fenced(CARD));
    for (const app of ["dark", "light"]) {
      document.body.className = app;
      expect([await scheme("rgb(244, 239, 230)"), await scheme("rgb(30, 31, 36)"), await scheme("none"), await scheme("rgba(0, 0, 0, 0.2)")]).toEqual(["light", "dark", app, app]);
    }
    document.body.className = "";
  });

  it("never shows a password field, as nobody should type one into a drawing", () => {
    show(fenced('<form style="padding:1px"><input type="Password" placeholder="Password"><input type="email"></form>'));
    expect([...page().querySelectorAll("input")].map((field) => field.getAttribute("type"))).toEqual(["text", "email"]);
  });

  const box = () => frames()[0].parentElement!;
  /** jsdom lays nothing out: what the page would measure in a frame of that height. */
  const lay = async (scrollHeight: (height: number) => number, top: (height: number) => number = () => 0, tall = 20, style = "") => {
    const view = frames()[0].contentWindow as unknown as { Element: typeof Element };
    const height = () => parseFloat(frames()[0].style.height);
    frames()[0].contentDocument!.body.innerHTML = `<div style="${style}">Plan</div>`;
    Object.defineProperty(view.Element.prototype, "scrollHeight", { configurable: true, get: () => scrollHeight(height()) });
    view.Element.prototype.getBoundingClientRect = () => ({ top: top(height()), bottom: top(height()) + tall }) as DOMRect;
    await act(async () => void fireEvent.load(frames()[0]));
  };

  it("is as tall as its page, up to a limit that Show all lifts", async () => {
    show(fenced(CARD));
    await lay(() => 300);
    expect(box().style.height).toBe("300px");
    expect(screen.queryByRole("button", { name: en.htmlShowAll })).toBeNull();

    await lay(() => 2000);
    expect(box().style.height).toBe("480px");
    expect(frames()[0].style.height).toBe("2000px");
    fireEvent.click(screen.getByRole("button", { name: en.htmlShowAll }));
    expect(box().style.height).toBe("2000px");
    fireEvent.click(screen.getByRole("button", { name: en.htmlShowLess }));
    expect(box().style.height).toBe("480px");
  });

  it("is as tall as its page without a scrollbar, which would make a wide picture lower", async () => {
    show(fenced(`<svg viewBox="0 0 400 200"><rect width="9" height="9"/></svg>`));
    const root = frames()[0].contentDocument!.documentElement;
    await lay(() => (root.style.overflow === "hidden" ? 344 : 340));
    expect(box().style.height).toBe("344px");
    expect(root.style.overflow).toBe("");
  });

  it("leaves the chat where it is scrolled to while it is measured", async () => {
    const chat = show(fenced(CARD));
    chat.scrollTop = 130;
    // A browser does this when what is in the chat gets shorter for a moment.
    await lay((height) => {
      if (height === 0) chat.scrollTop = 0;
      return 300;
    });
    expect(box().style.height).toBe("300px");
    expect(chat.scrollTop).toBe(130);
  });

  it.each([
    ["is centred", 200, (height: number) => (height - 200) / 2, "", 232],
    ["is centred and taller than the box", 700, (height: number) => (height - 700) / 2, "", 732],
    ["sits a third from the top", 200, (height: number) => height * 0.3 - 100, "", 366],
    ["sits at the bottom", 80, (height: number) => height - 80, "position:absolute", 112],
  ])("makes room for all of a page that %s", async (_, tall, top, style, expected) => {
    show(fenced(CARD));
    await lay((height) => Math.max(height, top(height) + tall), top, tall, style);
    expect(frames()[0].style.height).toBe(`${expected}px`);
  });

  it("moves a page down that begins above the top, but not what is hidden up there on purpose", async () => {
    show(fenced(CARD));
    await lay(() => 150, () => -40);
    expect(frames()[0].style.height).toBe("190px");
    expect(frames()[0].contentDocument!.documentElement.style.paddingTop).toBe("40px");
    await lay(() => 150, () => -40, 20, "position:absolute");
    expect(frames()[0].style.height).toBe("150px");
    expect(frames()[0].contentDocument!.documentElement.style.paddingTop).toBe("");
  });
});

describe("HTML in a reply without a fence", () => {
  const after = "\n\nAnd the text goes on.";

  it("is drawn in the same frame when it has a look of its own, blank lines and all", () => {
    for (const source of [CARD, CARD.replace("\n  <a", "\n\n  <a"), `<style>.a{color:red}</style>\n\n<div class="a">\n\n<h3>Hello</h3>\n</div>`, '<svg width="9" height="9"><circle r="4"/></svg>']) {
      const root = show(source + after);
      expect(frames(), source).toHaveLength(1);
      expect(frames()[0].srcdoc).toMatch(/Hello|circle/);
      expect(root.querySelector(".markdown-body [style], h3")).toBeNull();
      expect(screen.getByText("And the text goes on.").tagName).toBe("P");
      cleanup();
    }
  });

  it("is drawn for its buttons and fields, which a text cannot show, but not when it only names them", () => {
    show(`<h2>Training week</h2>\n<label>Goal pace <input type="range"></label>\n<button>Done</button>${after}`);
    expect(page().querySelectorAll("input, button")).toHaveLength(2);
    cleanup();
    for (const source of ["A `<button>` sends the form.", "<button> is the tag for it."]) show(source + after);
    expect(frames()).toHaveLength(0);
  });

  it("stays in the text when it is a small tag or has no look", () => {
    const root = show('Press <kbd>Ctrl</kbd>, H<sub>2</sub>O and <span style="color: red">red</span>.\n\n<details><summary>More</summary>\n\nHidden **text**\n\n</details>');
    expect(frames()).toHaveLength(0);
    expect([...root.querySelectorAll("kbd, sub, span[style], details strong")].map((element) => element.textContent)).toEqual(["Ctrl", "2", "red", "text"]);
  });

  it("shows a tag nobody closed as it was written, and the text after it stays as it is", () => {
    const root = show("I can include a link <a> but not <b> here.\n\nThe next paragraph.\n\n<i>\n\nThe last one.");
    expect(root.querySelector("a, b, i")).toBeNull();
    expect(root.textContent).toContain("a link <a> but not <b> here.");
    expect(root.textContent).toContain("<i>");
    expect(screen.getByText("The last one.").tagName).toBe("P");
  });

  it("reads long runs of comments and open tags without a pause", () => {
    const started = performance.now();
    for (const piece of ["<!-- a -->", "<!--", "<div ", "<div '", "<"]) show(`<!-- b -->${piece.repeat(4000)}`);
    show(`<!-- b --><${"a".repeat(80_000)}`);
    expect(performance.now() - started).toBeLessThan(5000);
  });

  it("does not take the text after a card that is never closed", () => {
    show(`<div style="color:red">Open${after}`);
    expect(frames()[0].srcdoc).not.toContain("goes on");
    expect(screen.getByText("And the text goes on.")).toBeTruthy();
  });
});

describe("while the reply is written", () => {
  const stream = (source: string, streaming = true) => <StreamingMarkdown source={source} streaming={streaming} animateOnMount={false} components={REPLY_COMPONENTS} drawsPages />;
  const asCode = (source: string) => <AsksForCodeContext.Provider value>{stream(source)}</AsksForCodeContext.Provider>;
  /** The carets that show. A drawing that says itself what is being made hides the one behind it. */
  const carets = () => [...document.querySelectorAll(".ember-caret")].filter((caret) => !caret.matches("pre:has([data-arriving]) + .ember-caret"));

  it.each([
    ["a fence", fenced(CARD)],
    ["a card in the text", CARD.replace("\n  <a", "\n\n  <a")],
  ])("%s is a drawing from its first line on, and the finished page takes its place", async (_, whole) => {
    const view = render(stream(whole.slice(0, 80)));
    const [draft] = frames();
    const place = draft.parentElement;
    for (let end = 80; end < whole.length; end += 7) {
      view.rerender(stream(whole.slice(0, end)));
      expect(frames(), `${end}`).toEqual([draft]);
      expect(document.querySelector("h3")).toBeNull();
      expect(carets()).toEqual([]);
      expect(code()).toEqual([]);
    }

    view.rerender(stream(`${whole}\n\nMore text`));
    await waitFor(() => expect(frames()).toHaveLength(2));
    const drawn = frames().find((frame) => frame !== draft)!;
    expect(drawn.parentElement).toBe(place);
    await act(async () => void fireEvent.load(drawn));
    await waitFor(() => expect(frames()).toEqual([drawn]));
    view.rerender(stream(`${whole}\n\nMore text and the end.`, false));
    await screen.findByText("end.");
    expect(frames()).toEqual([drawn]);
  });

  it.each([
    ["shown as code", "```html\n<button>Save</button>\n<p"],
    ["in a list", "1. One\n\n   ```html\n   <button>Save</button>\n   <p"],
    ["not decided yet", "```html\n<butt"],
  ])("a page %s has the caret, like any other code", (_, source) => {
    render(asCode(source));
    expect(frames()).toEqual([]);
    expect(carets()).toHaveLength(1);
  });

  it("each page in a list is whole as soon as its own fence closes", async () => {
    const item = (n: number) => `${n}. One\n\n   ${fenced(CARD).split("\n").join("\n   ")}\n\n`;
    const both = item(1) + item(2);
    const view = render(stream(both.slice(0, item(1).length + 80)));
    await waitFor(() => expect(frames()).toHaveLength(2));
    expect(document.querySelectorAll("[data-arriving]")).toHaveLength(1);
    view.rerender(stream(both));
    await waitFor(() => expect(frames()).toHaveLength(3));
    expect(screen.getAllByRole("status")).toHaveLength(1);
  });
});
