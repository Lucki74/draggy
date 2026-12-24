// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
// @ts-expect-error untyped browser module
import { toBase64 } from "../../../shared/remote-client/noise.js";
// @ts-expect-error untyped browser module
import { isFrameMessage, relayHost, safeExternalUrl, start } from "../../../shared/remote-client/client.js";

const encoder = new TextEncoder();

function makeRoot() {
  document.body.innerHTML = `
    <div id="draggy-remote">
      <main class="splash">
        <h1 data-title></h1>
        <p data-hint></p>
        <progress data-bar max="1" hidden></progress>
        <button type="button" data-action hidden></button>
        <button type="button" data-cancel hidden></button>
      </main>
    </div>
  `;
  return document.getElementById("draggy-remote")!;
}

const offerHash = (relay: string) =>
  `#${toBase64(encoder.encode(JSON.stringify({ v: 1, relay, room: "AAAAAAAAAAAAAAAAAAAAAA", key: "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB", secret: "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC" })))}`;

describe("pairing link confirmation", () => {
  const opened: string[] = [];
  class FakeSocket {
    binaryType = "arraybuffer";
    constructor(url: string) {
      opened.push(url);
    }
    close() {}
  }

  beforeEach(() => {
    opened.length = 0;
    localStorage.clear();
    history.replaceState(null, "", "/");
    vi.stubGlobal("WebSocket", FakeSocket);
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("extracts the relay host without userinfo", () => {
    expect(relayHost("wss://relay.draggy.org/")).toBe("relay.draggy.org");
    expect(relayHost("wss://relay.draggy.org@evil.example/")).toBe("evil.example");
  });

  it("allows only http and https external URLs and checks frame origin and source", () => {
    expect(safeExternalUrl("https://example.com/a")).toBe("https://example.com/a");
    expect(safeExternalUrl("http://example.com")).toBe("http://example.com/");
    expect(safeExternalUrl("javascript:alert(1)")).toBeNull();
    expect(safeExternalUrl("data:text/html,<script>alert(1)</script>")).toBeNull();
    expect(safeExternalUrl("not a url")).toBeNull();

    const frameWindow = {} as Window;
    const otherWindow = {} as Window;
    expect(isFrameMessage({ source: frameWindow, origin: "null", data: { t: "ready" } }, frameWindow)).toBe(true);
    expect(isFrameMessage({ source: otherWindow, origin: "null", data: { t: "ready" } }, frameWindow)).toBe(false);
    expect(isFrameMessage({ source: frameWindow, origin: "https://relay.draggy.org", data: { t: "ready" } }, frameWindow)).toBe(false);
    expect(isFrameMessage({ source: frameWindow, origin: "null", data: "raw" }, frameWindow)).toBe(false);
  });

  it("asks before pairing when opening a link, and waits on cancel", async () => {
    history.replaceState(null, "", `/${offerHash("wss://evil.example")}`);
    const root = makeRoot();
    await start(root);
    expect(opened).toEqual([]);
    expect(root.dataset.state).toBe("confirm");
    expect(root.querySelector("[data-hint]")?.textContent).toContain("evil.example");
    (root.querySelector("[data-cancel]") as HTMLButtonElement).click();
    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(opened).toEqual([]);
    expect(root.dataset.state).toBe("unpaired");
  });

  it("warns before replacing an existing pairing and keeps the current PC on cancel", async () => {
    localStorage.setItem(
      "draggy-remote",
      JSON.stringify({ relay: "wss://home.example", room: "oldroom", key: "oldkey", private: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA" }),
    );
    history.replaceState(null, "", `/${offerHash("wss://evil.example")}`);
    const root = makeRoot();
    await start(root);
    window.dispatchEvent(new Event("online"));
    document.dispatchEvent(new Event("visibilitychange"));
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(opened).toEqual([]);
    expect(root.dataset.state).toBe("confirm");
    expect(root.querySelector("[data-hint]")?.textContent).toContain("home.example");
    expect(root.querySelector("[data-hint]")?.textContent).toContain("evil.example");
    (root.querySelector("[data-cancel]") as HTMLButtonElement).click();
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(opened).toEqual(["wss://home.example/device/oldroom"]);
    expect(JSON.parse(localStorage.getItem("draggy-remote")!).relay).toBe("wss://home.example");
  });
});
