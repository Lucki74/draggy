// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, renderHook, screen, waitFor } from "@testing-library/react";

/** On a Mac the title bar leaves room for the traffic lights, which full screen hides along with the gap. */

const win = vi.hoisted(() => {
  Object.defineProperty(navigator, "userAgent", { value: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15", configurable: true });
  return {
    isFullscreen: vi.fn(async () => false),
    isMaximized: vi.fn(async () => false),
    resized: [] as (() => void)[],
    stopped: vi.fn(),
    onResized: vi.fn(async (handler: () => void) => {
      win.resized.push(handler);
      return win.stopped;
    }),
  };
});

vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => win }));

const { followPageZoom, topRowSizes, useTitleBarStart } = await import("../app/windowChrome");
const { default: TitleBar } = await import("../app/TitleBar");
const { WindowBar } = await import("../app/WindowControls");
const { Lightbox } = await import("../ui/Lightbox");

const t = (key: string) => key;

afterEach(() => {
  cleanup();
  win.resized.length = 0;
  vi.clearAllMocks();
});

describe("the title bar's start on macOS", () => {
  it("leaves room for the traffic lights in a window", async () => {
    const { result } = renderHook(() => useTitleBarStart());
    await act(async () => {});
    expect(result.current).toBe("ps-[var(--top-row-buttons)]");
  });

  it("drops that room in full screen and takes it back on leaving", async () => {
    const { result } = renderHook(() => useTitleBarStart());
    await act(async () => {});
    win.isFullscreen.mockResolvedValue(true);
    act(() => win.resized.forEach((handler) => handler()));
    await waitFor(() => expect(result.current).toBe("ps-3"));

    win.isFullscreen.mockResolvedValue(false);
    act(() => win.resized.forEach((handler) => handler()));
    await waitFor(() => expect(result.current).toBe("ps-[var(--top-row-buttons)]"));
  });

  it("keeps the latest full screen state when an older read answers last", async () => {
    let answerOld: (value: boolean) => void = () => undefined;
    win.isFullscreen.mockImplementationOnce(() => new Promise<boolean>((resolve) => (answerOld = resolve)));
    const { result } = renderHook(() => useTitleBarStart());
    win.isFullscreen.mockResolvedValue(false);
    act(() => win.resized.forEach((handler) => handler()));
    await act(async () => {});
    await act(async () => answerOld(true));
    expect(result.current).toBe("ps-[var(--top-row-buttons)]");
  });

  it("opens in full screen without the gap", async () => {
    win.isFullscreen.mockResolvedValue(true);
    const { result } = renderHook(() => useTitleBarStart());
    await waitFor(() => expect(result.current).toBe("ps-3"));
  });

  it("stops listening to resizes when the title bar goes", async () => {
    const { unmount } = renderHook(() => useTitleBarStart());
    await act(async () => {});
    unmount();
    await waitFor(() => expect(win.stopped).toHaveBeenCalledOnce());
  });
});

/** macOS centers its window buttons in the 52 points of the empty toolbar that `top_row.rs` adds, whatever the page does. */
describe("the top row on macOS", () => {
  const rowHeight = () => document.documentElement.style.getPropertyValue("--top-row-height");

  it.each([0.2, 0.8, 1, 1.2, 1.4, 2, 10])("has its middle 26 points down and starts after the buttons at zoom %s", (zoom) => {
    const sizes = topRowSizes(zoom);
    expect((parseFloat(sizes["--top-row-height"]) * zoom) / 2).toBeCloseTo(26);
    expect(parseFloat(sizes["--top-row-buttons"]) * zoom).toBeCloseTo(88);
  });

  it("follows the page's zoom, and an older answer that comes last changes nothing", async () => {
    const answers: ((zoom: number) => void)[] = [];
    vi.stubGlobal("draggy", { pageZoom: () => new Promise<number>((resolve) => answers.push(resolve)) });
    followPageZoom();
    expect(rowHeight()).toBe("52px");
    window.dispatchEvent(new Event("resize"));
    await act(async () => answers[1](2));
    await act(async () => answers[0](1));
    expect(rowHeight()).toBe("26px");
    vi.unstubAllGlobals();
  });

  const row = (props: Partial<Parameters<typeof TitleBar>[0]> = {}) =>
    render(<TitleBar t={t} sidebarOpen onToggleSidebar={() => {}} title="Harbour tides" {...props} />);
  const sidebarTop = () => document.querySelector<HTMLElement>("[data-region=sidebar-top]")!;

  it("is as high as the toolbar and has no line below it", async () => {
    row();
    await act(async () => {});
    const classes = screen.getByRole("banner").className.split(/\s+/);
    expect(classes).toContain("h-[var(--top-row-height)]");
    expect(classes).not.toContain("border-b");
  });

  it("continues the sidebar up to the window's edge while the sidebar shows", async () => {
    const { rerender } = row();
    await act(async () => {});
    expect(sidebarTop().style.width).toBe("var(--sidebar-width)");
    rerender(<TitleBar t={t} sidebarOpen={false} onToggleSidebar={() => {}} />);
    expect(sidebarTop().style.width).toBe("0px");
    rerender(<TitleBar t={t} sidebarOpen sidebarCovered onToggleSidebar={() => {}} />);
    expect(sidebarTop().style.width).toBe("0px");
  });

  it("shows the chat's title, and drags the window from it", async () => {
    row();
    await act(async () => {});
    expect(screen.getByText("Harbour tides").hasAttribute("data-tauri-drag-region")).toBe(true);
  });

  it("keeps the same height on screens without a title bar", () => {
    const { container } = render(<WindowBar t={t} />);
    expect(container.firstElementChild?.className.split(/\s+/)).toContain("h-[var(--top-row-height)]");
  });

  it("stays free above a full-size picture", () => {
    render(<Lightbox open src="data:," alt="Harbour" onClose={() => {}} />);
    expect(screen.getByRole("dialog").className.split(/\s+/)).toContain("top-[var(--top-row-height)]");
  });
});
