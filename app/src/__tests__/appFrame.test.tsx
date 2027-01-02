// @vitest-environment jsdom
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import AppFrame from "../chat/AppFrame";
import { ProjectRulesContext } from "../chat/projectRulesContext";
import { MAX_WIDGET_SOURCE, MAX_WIDGET_HEIGHT } from "../chat/widget";
import { describeMcpTool } from "../tools/mcp";
import { registerTools, unregisterTool } from "../tools/registry";
import type { PermissionRule } from "../types";
import { translations } from "../translations";

/** The widget as it appears in a reply. Nothing about it is put into this document: the markup goes
 * to the main process and comes back as an address, which is the whole point of the arrangement. */

const t = (key: string) => translations.en[key] || key;

const frameOf = () => document.querySelector("iframe") as HTMLIFrameElement | null;

/** A postMessage arriving at the app, from whoever the test says sent it. */
const send = async (source: unknown, data: unknown) => {
  const event = new MessageEvent("message", { data });
  Object.defineProperty(event, "source", { value: source });

  await act(async () => {
    fireEvent(window, event);
  });
};

const stage = vi.fn(async (_html: string, _nonce: string) => ({
  success: true,
  token: "abc123",
  url: "widget://abc123/",
}));
const release = vi.fn(async () => ({ success: true }));

/** The first widget loads what builds its page. A busy computer needs longer for it than a test waits. */
beforeAll(() => Promise.all([import("../chat/framePage"), import("../chat/widgetFonts")]), 60_000);
beforeEach(() => {
  stage.mockClear();
  release.mockClear();
  (window as unknown as { draggy: unknown }).draggy = {
    widgets: { stage, release },
  };
});

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

/** Renders and lets the staging promise settle. */
const show = async (props: Parameters<typeof AppFrame>[0], isRefused = false) => {
  await act(async () => {
    render(<AppFrame {...props} />);
  });
  // The page is built by code that loads with the first widget.
  if (!isRefused) await waitFor(() => expect(stage).toHaveBeenCalled());
  await act(async () => {});
};

describe("a widget in the timeline", () => {
  it("says which extension sent it, and that it is walled off", async () => {
    await show({ serverId: "github", html: "<p>hi</p>", t });

    expect(screen.getByText("github")).toBeTruthy();
    expect(screen.getByText(translations.en.widgetSandboxed)).toBeTruthy();
  });

  it("hands the markup to the main process rather than the page", async () => {
    await show({ serverId: "github", html: "<p>hi</p>", t });

    const [html, nonce] = stage.mock.calls[0];
    expect(html).toContain("<body><p>hi</p></body>");
    expect(nonce).toMatch(/^[0-9a-f]{32}$/);
    expect(document.body.innerHTML).not.toContain("<p>hi</p>");
    expect(frameOf()?.getAttribute("srcdoc")).toBeFalsy();
  });

  it("loads the frame from the address it was given", async () => {
    await show({ serverId: "github", html: "<p>hi</p>", t });

    expect(frameOf()?.getAttribute("src")).toBe("widget://abc123/");
  });

  it("lets the widget run scripts and nothing more, so it shares an origin with nobody", async () => {
    await show({ serverId: "github", html: "<p>hi</p>", t });

    expect(frameOf()?.getAttribute("sandbox")).toBe("allow-scripts");
  });

  it.each([
    [undefined, translations.en.widgetFailed],
    ["too large", translations.en.widgetTooLarge],
  ])("shows no frame when staging fails, and says so: %s", async (reason, line) => {
    stage.mockResolvedValueOnce({ success: false, reason } as never);

    await show({ serverId: "github", html: "<p>hi</p>", t });

    expect(frameOf()).toBeNull();
    expect(screen.getByText(line)).toBeTruthy();
  });

  it("takes a large widget by what was written, whatever its finished page adds, and says when it is too large", async () => {
    const script = "f(()=>1);".repeat(22_000);
    await show({ serverId: "github", html: `<script>${script}</script>`, t });
    expect(stage.mock.calls[0][0].length).toBeGreaterThan(MAX_WIDGET_SOURCE);
    expect(frameOf()).toBeTruthy();
    cleanup();
    stage.mockClear();

    await show({ serverId: "github", html: "x".repeat(MAX_WIDGET_SOURCE + 1), t }, true);
    expect(stage).not.toHaveBeenCalled();
    expect(screen.getByText(translations.en.widgetTooLarge)).toBeTruthy();
  });

  it("says when it was stopped", async () => {
    await show({ serverId: "github", html: "<p>hi</p>", t });

    await send(frameOf()!.contentWindow, { type: "trouble", isSlow: true });

    expect(screen.getByText(translations.en.htmlTooSlow)).toBeTruthy();
  });

  it("says when code it made from text was refused, and keeps quiet about an error of its own", async () => {
    await show({ serverId: "github", html: "<p>hi</p>", t });

    await send(frameOf()!.contentWindow, { type: "trouble", text: "x is not defined" });
    expect(screen.queryByText(translations.en.htmlTrouble)).toBeNull();

    await send(frameOf()!.contentWindow, { type: "trouble", text: "A loop cannot be made from text here.", isRefused: true });
    expect(screen.getByText(translations.en.htmlTrouble)).toBeTruthy();
  });

  it("forgets the widget when the reply goes away", async () => {
    await show({ serverId: "github", html: "<p>hi</p>", t });

    cleanup();

    expect(release).toHaveBeenCalledWith("abc123");
  });
});

describe("what the frame is allowed to ask for", () => {
  it("grows to the height the widget reports", async () => {
    await show({ serverId: "github", html: "<p>hi</p>", t });

    const frame = frameOf() as HTMLIFrameElement;
    Object.defineProperty(frame, "contentWindow", { value: { name: "widget" } });

    await send(frame.contentWindow, { type: "resize", height: 300 });

    expect(frame.style.height).toBe("300px");
  });

  it("will not grow past the cap however loudly it asks", async () => {
    await show({ serverId: "github", html: "<p>hi</p>", t });

    const frame = frameOf() as HTMLIFrameElement;
    Object.defineProperty(frame, "contentWindow", { value: { name: "widget" } });

    await send(frame.contentWindow, { type: "resize", height: 99999 });

    expect(frame.style.height).toBe(`${MAX_WIDGET_HEIGHT}px`);
  });

  it("ignores a message from somewhere other than the frame", async () => {
    const onCall = vi.fn(async () => ({ success: true, text: "ran" }));
    await show({ serverId: "github", html: "<p>hi</p>", t, onCall });

    const frame = frameOf() as HTMLIFrameElement;
    Object.defineProperty(frame, "contentWindow", { value: { name: "widget" } });

    await send({ name: "somewhere else" }, {
      type: "tool",
      name: "list_issues",
      args: {},
    });

    expect(onCall).not.toHaveBeenCalled();
    expect(frame.style.height).toBe("160px");
  });

  it("runs a tool the widget asks for and answers into the frame", async () => {
    const onCall = vi.fn(async () => ({ success: true, text: "two issues" }));
    await show({ serverId: "github", html: "<p>hi</p>", t, onCall });

    const frame = frameOf() as HTMLIFrameElement;
    const postMessage = vi.fn();
    Object.defineProperty(frame, "contentWindow", { value: { postMessage } });

    await send(frame.contentWindow, {
      type: "tool",
      name: "list_issues",
      args: { repo: "draggy" },
    });

    expect(onCall).toHaveBeenCalledWith("github", "list_issues", { repo: "draggy" });
    expect(postMessage).toHaveBeenCalledWith(
      { type: "toolResult", name: "list_issues", success: true, text: "two issues" },
      expect.anything(),
    );
  });
});

describe("a widget's call and the rules of the project", () => {
  /** The answer the widget gets, and what reached the server. */
  async function asked(args: Record<string, unknown>, rules: Partial<PermissionRule>[] | null, files?: Record<string, unknown>) {
    const call = vi.fn(async () => ({ success: true, text: "read" }));
    Object.assign((window as unknown as { draggy: object }).draggy, { mcp: { call }, files });
    const inputSchema = { properties: { path: { type: "string" }, options: { type: "object" } } };
    registerTools([describeMcpTool("docs", { name: "read", qualifiedName: "docs__read", description: "Reads.", inputSchema, annotations: { readOnlyHint: true } }, call)]);
    const held = rules && { rules: rules.map((rule) => ({ id: "r", effect: "deny", ...rule }) as PermissionRule), folder: "/p" };
    await act(async () => {
      render(
        <ProjectRulesContext.Provider value={held}>
          <AppFrame serverId="docs" html="<p>hi</p>" t={t} />
        </ProjectRulesContext.Provider>,
      );
    });
    const postMessage = vi.fn();
    const frame = frameOf() as HTMLIFrameElement;
    Object.defineProperty(frame, "contentWindow", { value: { postMessage } });
    await send(frame.contentWindow, { type: "tool", name: "read", args });
    await vi.waitFor(() => expect(postMessage).toHaveBeenCalled());
    unregisterTool("docs__read");
    cleanup();
    return { success: postMessage.mock.calls[0][0].success, error: postMessage.mock.calls[0][0].error, ran: call.mock.calls.length };
  }
  const refused = { success: false, error: expect.stringContaining("Permissions"), ran: 0 };
  const ran = { success: true, error: undefined, ran: 1 };
  const secret = { kind: "path", value: "/p/secret" } as const;

  it("runs when no rule blocks it", async () => {
    expect(await asked({ path: "open/a.txt" }, [secret])).toEqual(ran);
    expect(await asked({ path: "open/a.txt" }, [{ kind: "tool", value: "docs__write" }])).toEqual(ran);
    expect(await asked({ path: "secret/a.txt" }, [{ ...secret, effect: "allow" }])).toEqual(ran);
  });

  it("is refused when a rule blocks the tool", async () => {
    expect(await asked({ path: "open/a.txt" }, [{ kind: "tool", value: "docs__read" }])).toEqual(refused);
  });

  it("is refused when a rule blocks one of its paths", async () => {
    expect(await asked({ path: "secret/a.txt" }, [secret])).toEqual(refused);
    expect(await asked({ options: { files: ["open/a.txt", "/p/secret/b.txt"] } }, [secret])).toEqual(refused);
    expect(await asked({ options: '{"uri":"file:///p/secret/b.txt"}' }, [secret])).toEqual(refused);
  });

  it("is refused when a path reaches a blocked one by another name", async () => {
    const blockedAliases = vi.fn(async (paths: string[]) => paths.map((path) => (path === "/p/link" ? ["/p/secret"] : [])));
    expect(await asked({ path: "link" }, [secret], { blockedAliases })).toEqual(refused);
    expect(await asked({ path: "open" }, [secret], { blockedAliases })).toEqual(ran);
    expect(await asked({ path: "open" }, [secret], { blockedAliases: () => Promise.reject(new Error("gone")) })).toEqual(refused);
  });

  it("is refused where nobody knows the rules", async () => {
    expect(await asked({ path: "open/a.txt" }, null)).toEqual(refused);
  });
});
