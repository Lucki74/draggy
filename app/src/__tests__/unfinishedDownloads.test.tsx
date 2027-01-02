// @vitest-environment jsdom
import { useEffect } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import ModelsPage from "../settings/ModelsPage";
import { useModelManager } from "../settings/useModelManager";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

const t = (key: string) => translations.en[key] || key;
const REFERENCE = "acme/Big-GGUF:Q4_K_M";
const PARTS = ["Big-Q4_K_M-00001-of-00002.gguf", "Big-Q4_K_M-00002-of-00002.gguf"];
const OLD = { filename: "Old-Q8_0-00001-of-00002.gguf", size: 3e9 };

/** What is unfinished on the pretend disk, and the downloads the page asked for. */
let disk: { filename: string; size: number }[];
let asked: { filename: string; fail: () => void; finish: () => void }[];
let gguf: Record<string, ReturnType<typeof vi.fn>>;

beforeEach(() => {
  localStorage.clear();
  installFakeDraggyApi();
  disk = [];
  asked = [];
  gguf = {
    listModels: vi.fn(async () => []),
    status: vi.fn(async () => null),
    onProgress: vi.fn(() => () => undefined),
    downloadModel: vi.fn(
      ({ filename }: { filename: string }) =>
        new Promise((resolve, reject) =>
          asked.push({ filename, fail: () => reject(new Error("Server returned HTTP 503")), finish: () => resolve({ success: true }) }),
        ),
    ),
    installModel: vi.fn(async () => ({ success: true })),
    cancelDownload: vi.fn(async () => {
      disk = disk.filter((entry) => entry.filename !== PARTS[0]);
      return { success: true };
    }),
    deleteModel: vi.fn(async () => true),
    listUnfinished: vi.fn(async () => disk),
    removeUnfinished: vi.fn(async (filename: string) => {
      disk = disk.filter((entry) => entry.filename !== filename);
      return { success: true };
    }),
  };
  Object.assign(window.draggy!, {
    gguf,
    resolveModelUrl: vi.fn(async () => ({
      url: "https://host/1",
      filename: PARTS[0],
      parts: PARTS.map((filename) => ({ url: `https://host/${filename}`, filename })),
    })),
  });
});

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
});

let manager: ReturnType<typeof useModelManager>;

function Page() {
  const current = useModelManager();
  useEffect(() => {
    manager = current;
  });
  return <ModelsPage manager={current} settings={defaultSettings} chatModel="" onUpdate={() => {}} t={t} />;
}

const row = (name: string) => document.querySelector<HTMLElement>(`[data-setting="${name}"]`);
const press = (name: string, button: string) => fireEvent.click(within(row(name)!).getByRole("button", { name: new RegExp(button) }));

/** Starts the split model and lets it fail in its second part, with the first one kept on the disk. */
async function failPartway() {
  render(<Page />);
  act(() => void manager.startPull(REFERENCE));
  await waitFor(() => expect(asked).toHaveLength(1));
  await act(async () => asked[0].finish());
  await waitFor(() => expect(asked).toHaveLength(2));
  disk = [{ filename: PARTS[0], size: 2e9 }];
  await act(async () => asked[1].fail());
  await waitFor(() => expect(row("Big")).toBeTruthy());
}

describe("unfinished downloads on the Models page", () => {
  it("shows no such group when there are none", async () => {
    render(<Page />);
    await waitFor(() => expect(gguf.listUnfinished).toHaveBeenCalled());
    expect(screen.queryByText(translations.en.unfinishedDownloads)).toBeNull();
  });

  it("lists a download that failed with its size, and goes on with the same model", async () => {
    await failPartway();
    expect(row("Big")!.textContent).toContain("2.0 GB on your disk");
    expect(row("Big")!.textContent).not.toContain(translations.en.unfinishedNoSource);

    press("Big", "Continue");
    await waitFor(() => expect(asked).toHaveLength(3));
    expect(window.draggy!.resolveModelUrl).toHaveBeenLastCalledWith(REFERENCE, { includeDraft: true });
    expect(row("Big")).toBeNull();
  });

  it("is still there after the failed download is dismissed, and dismissing deletes nothing", async () => {
    await failPartway();
    await act(async () => manager.cancelPull(REFERENCE));
    expect(manager.pulls).toEqual([]);
    expect(row("Big")).toBeTruthy();
    expect(gguf.cancelDownload).not.toHaveBeenCalled();
    expect(gguf.removeUnfinished).not.toHaveBeenCalled();
  });

  it("removes it after a question, together with the failed entry, and never as an installed model", async () => {
    await failPartway();
    press("Big", "Remove");
    expect(gguf.removeUnfinished).not.toHaveBeenCalled();
    await act(async () => fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Remove" })));
    expect(gguf.removeUnfinished).toHaveBeenCalledWith(PARTS[0]);
    await waitFor(() => expect(row("Big")).toBeNull());
    expect(manager.pulls).toEqual([]);
    expect(gguf.deleteModel).not.toHaveBeenCalled();
  });

  it("offers only Remove, and says why, when nothing says where the model came from", async () => {
    disk = [OLD];
    render(<Page />);
    await waitFor(() => expect(row("Old")).toBeTruthy());
    expect(within(row("Old")!).queryByRole("button", { name: /Continue/ })).toBeNull();
    expect(within(row("Old")!).getByRole("button", { name: /Remove/ })).toBeTruthy();
    expect(row("Old")!.textContent).toContain("Source not known, download the model again to finish it");
  });

  it("keeps a copy of a damaged list of sources when the next download writes a new one", async () => {
    localStorage.setItem("draggy_unfinished_downloads", '{"Kept-Q4');
    await failPartway();
    expect(localStorage.getItem("draggy_unfinished_downloads")).toContain(REFERENCE);
    expect(localStorage.getItem("draggy_unfinished_downloads_damaged")).toBe('{"Kept-Q4');
  });

  it("is gone once the user cancels the download that went on", async () => {
    await failPartway();
    press("Big", "Continue");
    await waitFor(() => expect(asked).toHaveLength(3));
    await act(async () => manager.cancelPull(REFERENCE));
    await waitFor(() => expect(gguf.cancelDownload).toHaveBeenCalledTimes(2));
    expect(row("Big")).toBeNull();
    // Left by something else later under the same name, it has no way to go on.
    disk = [{ filename: PARTS[0], size: 1e9 }];
    act(() => manager.refresh());
    await waitFor(() => expect(row("Big")).toBeTruthy());
    expect(within(row("Big")!).queryByRole("button", { name: /Continue/ })).toBeNull();
  });
});
