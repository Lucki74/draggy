// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import UnusedImageFiles from "../settings/UnusedImageFiles";
import { translations } from "../translations";
import type { UnusedImageFile } from "../types";

const t = (key: string) => translations.en[key] || key;
const ENCODER = { filename: "Qwen3-4B-Instruct-2507-Q4_K_M.gguf", size: 2_497_281_120, models: ["Z-Image"] };
const VAE = { filename: "z-image-ae.safetensors", size: 335_304_388, models: ["Z-Image", "FLUX.1"] };

/** The app's side: what is unused now, and what a removal does. */
function install(files: UnusedImageFile[], remove: (names: string[]) => Promise<string[]>) {
  const disk = { files };
  const removeUnusedParts = vi.fn(async (names: string[]) => {
    const stayed = await remove(names);
    disk.files = disk.files.filter((file) => stayed.includes(file.filename));
    return stayed;
  });
  const unusedParts = vi.fn(async () => disk.files);
  (window as unknown as { draggy: unknown }).draggy = { sd: { unusedParts, removeUnusedParts } };
  return { disk, unusedParts, removeUnusedParts };
}

const show = (pulls = 0) => <UnusedImageFiles models={null} pulls={pulls} t={t} />;

async function confirm() {
  fireEvent.click(await screen.findByRole("button", { name: "Move to trash" }));
  const dialog = await screen.findByRole("dialog");
  fireEvent.click(within(dialog).getByRole("button", { name: "Move to trash" }));
}

afterEach(() => {
  cleanup();
  delete (window as { draggy?: unknown }).draggy;
});

describe("files no picture model uses", () => {
  it("shows nothing when there are none", async () => {
    const { unusedParts } = install([], async () => []);
    const { container } = render(show());
    await waitFor(() => expect(unusedParts).toHaveBeenCalled());
    expect(container.innerHTML).toBe("");
  });

  it("lists each file with its size and models, and asks once before it moves them", async () => {
    const { removeUnusedParts } = install([VAE, ENCODER], async () => []);
    render(show());
    expect(await screen.findByText(ENCODER.filename)).toBeTruthy();
    expect(screen.getByText("2.5 GB · for Z-Image")).toBeTruthy();
    expect(screen.getByText("335 MB · for Z-Image or FLUX.1")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Move to trash" }));
    const dialog = await screen.findByRole("dialog", { name: "Move 2.8 GB to the trash?" });
    expect(within(dialog).getByText(/can't tell if you put one of these files there yourself/)).toBeTruthy();
    fireEvent.click(within(dialog).getByText("Cancel"));
    expect(removeUnusedParts).not.toHaveBeenCalled();

    await confirm();
    const moved = await screen.findByText("Moved 2.8 GB to the trash.");
    expect(removeUnusedParts.mock.calls).toEqual([[[VAE.filename, ENCODER.filename]]]);
    expect(document.activeElement).toBe(moved);
    expect(screen.queryByText("Files no model uses")).toBeNull();
  });

  it("names a file that could not be moved and keeps only that one in the list", async () => {
    install([VAE, ENCODER], async () => [VAE.filename]);
    render(show());
    await confirm();
    expect((await screen.findByRole("alert")).textContent).toBe(`Could not move to the trash: ${VAE.filename}`);
    expect(screen.queryByText(ENCODER.filename)).toBeNull();
    expect(screen.getByText("335 MB in total")).toBeTruthy();
  });

  it("names every file when the whole call fails", async () => {
    install([VAE, ENCODER], async () => Promise.reject(new Error("no folder")));
    render(show());
    await confirm();
    expect((await screen.findByRole("alert")).textContent).toContain(`${VAE.filename} and ${ENCODER.filename}`);
  });

  it("looks again when a download starts", async () => {
    const { disk } = install([VAE], async () => []);
    const { rerender } = render(show());
    await screen.findByText(VAE.filename);
    disk.files = [];
    rerender(show(1));
    await waitFor(() => expect(screen.queryByText(VAE.filename)).toBeNull());
  });
});
