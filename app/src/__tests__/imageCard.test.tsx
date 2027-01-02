// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import ImageCard from "../chat/ImageCard";
import { MediaProvider } from "../media/MediaProvider";
import { ImageModelRow } from "../settings/ImageModelsSection";
import { useImageEngine } from "../images/useImageEngine";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import type { ImageEngineStatus, ImageModelEntry, ImageStepInfo, SearchStep } from "../types";

/** The card and the engine group wired to the bridge, which is where image generation can break
 * without any calculation being wrong. */

const t = (key: string) => translations.en[key] ?? key;

function step(image: ImageStepInfo): SearchStep {
  return { id: "s1", type: "image", content: image.prompt, isComplete: image.status === "done", image };
}

beforeEach(() => {
  installFakeDraggyApi();
});

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
  vi.restoreAllMocks();
});

const bridge = () =>
  window.draggy as unknown as { sd: Record<string, unknown>; files: Record<string, unknown> } & Record<string, unknown>;

const renderInApp = (card: ReactNode) => render(<MediaProvider workspaceId="w" notify={() => {}}>{card}</MediaProvider>);

/** The picture is drawn once its row is opened. */
const openRow = () => fireEvent.click(screen.getByTestId("step-details-toggle"));

describe("the image card", () => {
  it("shows a message, not a broken image, when the picture cannot load", () => {
    render(<ImageCard step={step({ prompt: "a pear", status: "done", filename: "a-pear.png", location: "created", path: "C:/a-pear.png", model: "sd15-q8" })} t={t} />);
    openRow();
    fireEvent.error(screen.getByAltText("a pear"));
    expect(screen.queryByAltText("a pear")).toBeNull();
    expect(screen.getByText(translations.en.imageUnavailable)).toBeTruthy();
  });

  it("says what it is doing and stops the job from its button", () => {
    const cancel = vi.fn(async () => ({ success: true }));
    bridge().sd.cancel = cancel;
    render(<ImageCard step={step({ prompt: "a fox", status: "generating", requestId: "r1", startedAt: Date.now() })} t={t} />);
    expect(screen.getByText("Generating image")).toBeTruthy();
    expect(screen.getByText("a fox")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(cancel).toHaveBeenCalledWith("r1");
  });

  it("holds the picture's place with a placeholder and no timer while it is drawn", () => {
    render(<ImageCard step={step({ prompt: "a fox", status: "loading-model", startedAt: Date.now() - 65_000 })} t={t} />);
    expect(screen.getByRole("status").getAttribute("aria-label")).toBe("Loading the image model");
    expect(screen.queryByText(/\d:\d\d/)).toBeNull();
    expect(screen.queryByText("a fox")).toBeNull();
  });

  it("says it is waiting for the engine", () => {
    render(<ImageCard step={step({ prompt: "a fox", status: "queued", queuePosition: 2 })} t={t} />);
    expect(screen.getByText("Waiting for the image engine")).toBeTruthy();
  });

  it("shows a finished picture from the output folder by its path, with its title and no stats", () => {
    render(
      <ImageCard
        step={step({ prompt: "a fox", title: "Fox in snow", imageId: "img_1", status: "done", location: "created", filename: "2026 fox.png", path: "C:/d/2026 fox.png", width: 768, height: 512, seed: 9, model: "Z-Image" })}
        t={t}
      />,
    );
    openRow();
    const image = screen.getByAltText("a fox") as HTMLImageElement;
    expect(image.getAttribute("src")).toBe("draggy://images/2026%20fox.png");
    expect(screen.getByText("Generated image")).toBeTruthy();
    expect(screen.getByText("Fox in snow")).toBeTruthy();
    expect(screen.queryByText(/768/)).toBeNull();
    expect(screen.queryByText(/seed/i)).toBeNull();
  });

  it("asks the app for a project picture, inside the conversation's folder", async () => {
    const open = vi.fn(async () => ({ success: true, address: "media/logo", path: "C:/p/public/logo.png", bytes: 1 }));
    Object.assign(bridge(), { media: { open } });

    render(
      <ImageCard
        step={step({ prompt: "logo", status: "done", location: "project", workspaceId: "w1", filename: "logo.png", path: "C:/p/public/logo.png" })}
        t={t}
      />,
    );
    await waitFor(() => openRow());
    expect(screen.getByAltText("logo").getAttribute("src")).toBe("draggy://media/logo");
    expect(open).toHaveBeenCalledWith("w1", "C:/p/public/logo.png");
  });

  it("shows a failure in words, with its link", () => {
    render(
      <ImageCard
        step={step({ prompt: "big", status: "error", error: "Not enough memory. [More about this error](https://docs.draggy.org/error#image-out-of-memory)" })}
        t={t}
      />,
    );
    expect(screen.getByText("Image failed")).toBeTruthy();
    expect(screen.getByRole("link", { name: "More about this error" }).getAttribute("href")).toBe(
      "https://docs.draggy.org/error#image-out-of-memory",
    );
  });

  it("tells a picture stopped by the user from one stopped when the app closed", () => {
    const { rerender } = render(<ImageCard step={step({ prompt: "a fox", status: "cancelled", finishedAt: 5 })} t={t} />);
    expect(screen.getByText("Stopped image")).toBeTruthy();
    expect(screen.queryByText("Stopped when Draggy closed")).toBeNull();
    rerender(<ImageCard step={step({ prompt: "a fox", status: "cancelled" })} t={t} />);
    expect(screen.getByText("Stopped when Draggy closed")).toBeTruthy();
  });

  it("opens the picture full screen and closes it again with Escape", () => {
    renderInApp(<ImageCard step={step({ prompt: "a fox", title: "Fox", status: "done", location: "created", filename: "f.png", path: "C:/f.png" })} t={t} />);
    openRow();
    fireEvent.click(screen.getByRole("button", { name: "Show full size: Fox" }));
    expect(screen.getByRole("dialog")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Close" })).toBeTruthy();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});

const model = (patch: Partial<ImageModelEntry> = {}): ImageModelEntry => ({
  id: "file:qwen-image-Q4_K_M.gguf",
  name: "qwen-image-Q4_K_M",
  variant: "",
  kind: "single",
  curated: false,
  installed: true,
  partial: false,
  size: 1000,
  vramGB: 0,
  defaults: { width: 512, height: 512, steps: 20, cfgScale: 7 },
  license: "",
  licenseUrl: "",
  files: [],
  ...patch,
});

describe("the image engine", () => {
  const status = (extra: Partial<ImageEngineStatus> = {}): ImageEngineStatus => ({
    success: true,
    installed: true,
    runner: "cuda",
    runners: ["cuda", "vulkan", "cpu"],
    defaultRunner: "cuda",
    model: "",
    ready: false,
    release: "master-898-2bb7294",
    models: [model()],
    ...extra,
  });

  function Probe() {
    useImageEngine();
    return null;
  }

  it("installs itself once an image model is on disk", async () => {
    const setupEngine = vi.fn(async () => ({ success: true, runner: "cuda" }));
    bridge().sd.status = async () => status({ installed: false, runner: null });
    bridge().sd.setupEngine = setupEngine;
    render(<Probe />);
    await waitFor(() => expect(setupEngine).toHaveBeenCalledTimes(1));
  });
});

describe("an installed image model", () => {
  it("is removed only after the confirmation names it", () => {
    const onRemove = vi.fn();
    render(<ImageModelRow entry={model({ name: "Z-Image", variant: "Q4" })} active onRemove={onRemove} t={t} />);
    expect(screen.getByRole("img", { name: "Image generation" })).toBeTruthy();
    expect(screen.getByText("Images")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "More: Z-Image Q4" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Remove" }));
    expect(onRemove).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog").textContent).toMatch(/Remove .*Z-Image Q4.*\?/);

    const confirm = screen.getAllByRole("button", { name: "Remove" }).at(-1) as HTMLElement;
    fireEvent.click(confirm);
    expect(onRemove).toHaveBeenCalledTimes(1);
  });
});
