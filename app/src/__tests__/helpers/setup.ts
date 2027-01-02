import { webcrypto } from "node:crypto";
import { ReadableStream } from "node:stream/web";
import { afterAll, afterEach } from "vitest";

/** Node 25 exposes its own `localStorage` global, unusable without a file, and it shadows the one
 * jsdom installs. Component tests get a working one here. */
class MemoryStorage implements Storage {
  private entries = new Map<string, string>();

  get length() {
    return this.entries.size;
  }

  key(index: number) {
    return [...this.entries.keys()][index] ?? null;
  }

  getItem(key: string) {
    return this.entries.get(key) ?? null;
  }

  setItem(key: string, value: string) {
    this.entries.set(key, String(value));
  }

  removeItem(key: string) {
    this.entries.delete(key);
  }

  clear() {
    this.entries.clear();
  }

  [name: string]: unknown;
}

const broken = typeof globalThis.localStorage?.setItem !== "function";

if (broken) {
  const storage = new MemoryStorage();
  for (const target of [globalThis, globalThis.window].filter(Boolean)) {
    Object.defineProperty(target, "localStorage", {
      value: storage,
      configurable: true,
      writable: true,
    });
  }
}

// jsdom has neither of these, and in the VM pool Node's own are out of reach.
if (!globalThis.crypto?.subtle) {
  Object.defineProperty(globalThis, "crypto", { value: webcrypto, configurable: true, writable: true });
}
globalThis.ReadableStream ??= ReadableStream as typeof globalThis.ReadableStream;

/** The handful of browser APIs jsdom leaves out that the interface calls without checking. Each is
 * a no-op: none of them decide anything under test. */
if (typeof window !== "undefined") {
  Element.prototype.scrollIntoView ??= () => {};
  Element.prototype.setPointerCapture = () => {};
  HTMLMediaElement.prototype.load = () => {};

  window.matchMedia ??= ((query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addListener: () => {},
    removeListener: () => {},
    addEventListener: () => {},
    removeEventListener: () => {},
    dispatchEvent: () => false,
  })) as typeof window.matchMedia;

  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };

  // A chat save waits 700 ms. One still queued when a file ends would fire after jsdom is gone.
  afterAll(async () => (await import("../../storage")).flushSessionSaves());

  // An error screen would otherwise hide a component that broke in a test. React reports each one here,
  // and a test that breaks one on purpose silences console.error.
  const caught: unknown[] = [];
  const report = console.error;
  console.error = (...args: unknown[]) => {
    if (args.some((arg) => typeof arg === "string" && arg.includes("using the error boundary you provided"))) caught.push(args.find((arg) => arg instanceof Error) ?? args);
    report(...args);
  };
  afterEach(() => {
    const [first] = caught.splice(0);
    if (first) throw first;
  });
}
