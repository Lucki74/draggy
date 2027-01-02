// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import LibraryPanel from "../settings/LibraryPanel";
import type { ModelManager, PullState } from "../settings/useModelManager";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

const t = (key: string) => translations.en[key] || key;

function managerPulling(pull: PullState | null): ModelManager {
  return {
    installed: [],
    unfinished: [],
    loaded: [],
    refresh: vi.fn(),
    pulls: pull ? [pull] : [],
    startPull: vi.fn(async () => true),
    cancelPull: vi.fn(),
    removeUnfinished: vi.fn(async () => undefined),
    remove: vi.fn(async () => true),
    unload: vi.fn(async () => undefined),
    error: "",
    vram: 0,
    unifiedMemory: false,
  };
}

function download(name: string): PullState {
  return { name, percent: 40, phase: "downloading", remainingSeconds: 90 };
}

beforeEach(() => {
  installFakeDraggyApi();
});

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
});

describe("LibraryPanel while a download is running", () => {
  it("ignores a chat model pulled from the Models tab and keeps Add folder", () => {
    const name = "ornith-ai/Ornith-1.5-35B-A3B-GGUF:Q4_K_M";
    render(<LibraryPanel workspaceId="chat" manager={managerPulling(download(name))} embedModel="" t={t} />);

    expect(screen.queryByText(name)).toBeNull();
    expect(screen.getByRole("button", { name: "Add folder" })).toBeTruthy();
  });

  it("shows the progress of an embedding model and hides Add folder", () => {
    render(
      <LibraryPanel workspaceId="chat" manager={managerPulling(download("nomic-embed-text"))} embedModel="" t={t} />,
    );

    expect(screen.getByText("nomic-embed-text")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Add folder" })).toBeNull();
  });
});

describe("LibraryPanel adding a folder before any embedding model is installed", () => {
  it("downloads the size-matched model by its repository, then indexes with the file that landed", async () => {
    const index = vi.fn(async () => ({ success: true }));
    (window as unknown as { draggy: unknown }).draggy = {
      library: {
        list: async () => ({ success: true, sources: [] }),
        onProgress: () => () => {},
        pickFolder: async () => ({ success: true, path: "/docs" }),
        index,
      },
      gguf: { listModels: async () => [{ filename: "embeddinggemma-2-Q8_0.gguf" }] },
    };
    const manager = { ...managerPulling(null), vram: 7 };

    render(<LibraryPanel workspaceId="chat" manager={manager} embedModel="" t={t} />);
    fireEvent.click(screen.getByRole("button", { name: "Add folder" }));

    await waitFor(() => expect(index).toHaveBeenCalled());
    expect(manager.startPull).toHaveBeenCalledWith("ggml-org/embeddinggemma-2-GGUF:Q8_0", { immediate: true });
    expect(index).toHaveBeenCalledWith("/docs", "embeddinggemma-2-Q8_0.gguf", "chat");
  });
});

describe("LibraryPanel after a run", () => {
  it("says how many files could not be indexed, until the next run", async () => {
    const results = [
      { success: true, indexed: 9, failed: 3, files: 12 },
      { success: true, skipped: 9, indexed: 3, failed: 0, files: 12 },
    ];
    (window as unknown as { draggy: unknown }).draggy = {
      library: {
        list: async () => ({ success: true, sources: [{ id: 1, path: "/docs", files: 9, chunks: 40 }] }),
        onProgress: () => () => {},
        index: async () => results.shift(),
      },
    };
    const installed = [{ name: "nomic-embed-text" }] as ModelManager["installed"];
    render(
      <LibraryPanel workspaceId="p" manager={{ ...managerPulling(null), installed }} embedModel="nomic-embed-text" t={t} />,
    );

    fireEvent.click(await screen.findByRole("button", { name: "Reindex" }));
    expect((await screen.findByRole("status")).textContent).toContain("3 of 12 files could not be indexed");

    fireEvent.click(await screen.findByRole("button", { name: "Reindex" }));
    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
    expect(results).toHaveLength(0);
  });
});
