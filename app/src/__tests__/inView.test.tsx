// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";
import InView from "../chat/InView";
import { createViewWatcher, ViewWatcherContext } from "../chat/viewWatcher";

/** Off-screen rows unmount but keep their height, so the scrollbar does not jump. */

interface Entry {
  target: Element;
  isIntersecting: boolean;
  boundingClientRect: { top: number; bottom: number; height: number };
  rootBounds: null;
}

let callback: ((entries: Entry[]) => void) | null = null;
const watched: Element[] = [];
let rowHeight = 0;
const disconnect = vi.fn();

class FakeObserver {
  constructor(received: (entries: Entry[]) => void) {
    callback = received;
  }
  observe(node: Element) {
    watched.push(node);
  }
  unobserve() {}
  disconnect = disconnect;
}

const intersect = (isIntersecting: boolean, index = 0) =>
  act(() =>
    callback?.([{ target: watched[index], isIntersecting, boundingClientRect: { top: 0, bottom: rowHeight, height: rowHeight }, rootBounds: null }]),
  );

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  callback = null;
  watched.length = 0;
  rowHeight = 0;
  disconnect.mockClear();
});

describe("InView", () => {
  it("renders children when IntersectionObserver is undefined", () => {
    vi.stubGlobal("IntersectionObserver", undefined);
    render(<InView>content</InView>);
    expect(screen.getByText("content")).toBeTruthy();
  });

  it("holds children back until the element is near the viewport", () => {
    vi.stubGlobal("IntersectionObserver", FakeObserver);
    render(<InView>content</InView>);
    expect(screen.queryByText("content")).toBeNull();
  });

  it("renders children when intersecting", () => {
    vi.stubGlobal("IntersectionObserver", FakeObserver);
    render(<InView>content</InView>);
    intersect(true);
    expect(screen.getByText("content")).toBeTruthy();
  });

  it("unmounts children when non-intersecting and keeps the measured height", () => {
    vi.stubGlobal("IntersectionObserver", FakeObserver);
    rowHeight = 150;
    const { container } = render(<InView estimatedHeight={72}>content</InView>);
    intersect(true);
    intersect(false);

    expect(screen.queryByText("content")).toBeNull();
    expect((container.firstChild as HTMLElement).style.minHeight).toBe("150px");
  });

  it("lays a new row out in full, and lets the browser skip it once its height is known", () => {
    vi.stubGlobal("IntersectionObserver", FakeObserver);
    const watcher = createViewWatcher({ keep: 1 });
    const { container } = render(
      <ViewWatcherContext.Provider value={watcher}>
        <InView estimatedHeight={72}>content</InView>
      </ViewWatcherContext.Provider>,
    );
    const row = container.firstChild as HTMLElement;
    intersect(true);
    expect(row.getAttribute("style") ?? "").toBe("");

    rowHeight = 150;
    intersect(false);
    expect(screen.getByText("content")).toBeTruthy();
    expect(row.style.getPropertyValue("contain-intrinsic-size") || row.getAttribute("style")).toContain("150px");
  });

  it("does not take the estimate of a row that opens out of view for its height", () => {
    vi.stubGlobal("IntersectionObserver", FakeObserver);
    rowHeight = 72;
    const { container } = render(<InView estimatedHeight={72}>content</InView>);
    intersect(false);
    intersect(true);
    expect((container.firstChild as HTMLElement).getAttribute("style") ?? "").toBe("");
  });

  it("keeps the rows that left last mounted when a list shares its watcher", () => {
    vi.stubGlobal("IntersectionObserver", FakeObserver);
    const watcher = createViewWatcher({ keep: 1 });
    render(
      <ViewWatcherContext.Provider value={watcher}>
        <InView>first</InView>
        <InView>second</InView>
      </ViewWatcherContext.Provider>,
    );
    intersect(true, 0);
    intersect(true, 1);
    intersect(false, 0);
    expect(screen.getByText("first")).toBeTruthy();

    intersect(false, 1);
    expect(screen.queryByText("first")).toBeNull();
    expect(screen.getByText("second")).toBeTruthy();
  });

  it("falls back to the estimated height when nothing was ever measured", () => {
    vi.stubGlobal("IntersectionObserver", FakeObserver);
    const { container } = render(<InView estimatedHeight={72}>content</InView>);
    expect((container.firstChild as HTMLElement).style.minHeight).toBe("72px");
  });

  it("renders children unconditionally when forceRender is true", () => {
    vi.stubGlobal("IntersectionObserver", FakeObserver);
    render(<InView forceRender>content</InView>);
    expect(screen.getByText("content")).toBeTruthy();
  });

  it("draws a row known to open in view before the observer has reported", () => {
    vi.stubGlobal("IntersectionObserver", FakeObserver);
    render(
      <>
        <InView startsInView>the answer</InView>
        <InView>an older turn</InView>
      </>,
    );
    expect(screen.queryByText("the answer")).not.toBeNull();
    expect(screen.queryByText("an older turn")).toBeNull();
  });
});
