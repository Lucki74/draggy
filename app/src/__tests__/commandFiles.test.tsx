// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MadeThings } from "../chat/MadeThings";
import { OpenOutsideContext } from "../chat/openFileContext";
import { MediaViewerContext } from "../media/openMedia";
import type { SearchStep } from "../types";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

const ran = (id: string, paths: string[], more?: boolean): SearchStep => ({
  id,
  type: "command",
  content: "Ran `x`",
  isComplete: true,
  commandFiles: { files: paths.map((path) => ({ path, workspaceId: "p1" })), ...(more ? { more } : {}) },
});

const open = vi.fn();

const found = vi.fn(async (_workspace: string | null, path: string) => ({ success: true, address: `media${path}`, path }) as object);
const viewed = vi.fn();

function show(steps: SearchStep[], find: (workspace: string | null, path: string) => Promise<object> = found) {
  installFakeDraggyApi();
  Object.assign(window.draggy!, { media: { open: find } });
  render(
    <OpenOutsideContext value={open}>
      <MediaViewerContext value={{ open: viewed, workspaceId: "p1", notify: () => {} }}>
        <MadeThings messageId="m" steps={steps} drawn={[]} />
      </MediaViewerContext>
    </OpenOutsideContext>,
  );
}

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
  open.mockReset();
  found.mockClear();
  viewed.mockReset();
});

describe("files that appeared while a reply's commands ran", () => {
  it("cannot pass for another kind by a mark in the name that turns its letters round", () => {
    show([ran("a", ["/p/photo\u202Efdp.html"])]);
    expect(screen.getByText("photofdp.html")).toBeTruthy();
  });

  it("stand below the answer with their name, and open where they are", () => {
    show([ran("a", ["/p/out/report.pdf"])]);
    expect(screen.getByRole("region", { name: "Files" })).toBeTruthy();
    expect(screen.getByText("report.pdf")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Open: report.pdf" }));
    expect(open).toHaveBeenCalledWith("/p/out/report.pdf", "p1");
  });

  it("are listed once, whichever commands touched them", () => {
    show([ran("a", ["/p/a.pdf", "/p/b.pdf"]), ran("b", ["/p/a.pdf"])]);
    expect(screen.getAllByRole("listitem")).toHaveLength(2);
  });

  it("are drawn when they are pictures, but an SVG is only named", async () => {
    show([ran("a", ["/p/chart.png", "/p/logo.svg"])]);
    expect((await screen.findByRole("img", { name: "chart.png" })).getAttribute("src")).toMatch(/media\/p\/chart\.png$/);
    expect(screen.getByText("logo.svg")).toBeTruthy();
    expect(found.mock.calls).toEqual([["p1", "/p/chart.png"]]);
  });

  it("play in the viewer when they are a sound or a video", () => {
    show([ran("a", ["/p/song.mp3"])]);
    fireEvent.click(screen.getByRole("button", { name: "Open: song.mp3" }));
    expect(viewed.mock.calls[0][0]).toMatchObject({ kind: "audio", source: { from: "project", workspaceId: "p1", path: "/p/song.mp3" } });
    expect(open).not.toHaveBeenCalled();
  });

  it("say so when a picture is gone, instead of drawing a broken one", async () => {
    show([ran("a", ["/p/chart.png"])], async () => ({ success: false, error: "gone" }));
    expect(await screen.findByText("no longer there")).toBeTruthy();
    expect(screen.queryByRole("img")).toBeNull();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("become one line for their folder when there are more than three", () => {
    show([ran("a", ["/p/charts/a/1.png", "/p/charts/b/2.png", "/p/charts/3.png", "/p/charts/4.png"])]);
    expect(screen.getByText("4 files in charts/")).toBeTruthy();
    expect(screen.queryByRole("img")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Open: 4 files in charts/" }));
    expect(open).toHaveBeenCalledWith("/p/charts", "p1");
  });

  it("say that there were more than the list holds", () => {
    show([ran("a", ["C:\\p\\charts\\1.png", "C:\\p\\charts\\2.png"], true)]);
    expect(screen.getByText("2+ files in charts/")).toBeTruthy();
  });

  it("add nothing when the commands left none", () => {
    show([{ ...ran("a", []), commandFiles: undefined }]);
    expect(document.body.textContent).toBe("");
  });
});
