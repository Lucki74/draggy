// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import KnowledgeStackPanel from "../settings/KnowledgeStackPanel";
import type { ModelManager } from "../settings/useModelManager";
import { translations } from "../translations";

const t = (key: string) => translations.en[key] || key;

const manager = {
  installed: [{ name: "nomic-embed-text" }],
  pulls: [],
  vram: 0,
} as unknown as ModelManager;

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("KnowledgeStackPanel", () => {
  it("saves a Qdrant store with its key and says the folders were indexed again", async () => {
    const setStack = vi.fn(async () => ({ success: true, rebuilt: true }));
    (window as unknown as { draggy: unknown }).draggy = {
      library: {
        stack: async () => ({
          success: true,
          settings: { embedder: { kind: "local" }, store: { kind: "embedded" } },
          keys: { embedder: { hasKey: false }, store: { hasKey: false } },
        }),
        setStack,
        onProgress: () => () => {},
      },
    };
    render(<KnowledgeStackPanel manager={manager} embedModel="" t={t} />);

    const save = screen.getByRole("button", { name: "Save" }) as HTMLButtonElement;
    expect(save.disabled).toBe(true);

    fireEvent.click(screen.getByRole("combobox", { name: /Vector store/ }));
    fireEvent.click(await screen.findByRole("option", { name: /Qdrant/ }));
    fireEvent.change(screen.getByLabelText("API key"), { target: { value: "secret" } });
    fireEvent.click(save);

    await waitFor(() => expect(screen.getByText("Saved, and every folder was indexed again.")).toBeTruthy());
    expect(setStack).toHaveBeenCalledWith(
      {
        embedder: { kind: "local" },
        store: { kind: "qdrant", url: "http://localhost:6333", collection: "draggy" },
      },
      { store: "secret" },
      expect.any(String),
    );
  });

  it("names the model and the database that run on this computer", () => {
    (window as unknown as { draggy: unknown }).draggy = {
      library: { stack: async () => null, setStack: vi.fn(), onProgress: () => () => {} },
    };
    const { rerender } = render(<KnowledgeStackPanel manager={manager} embedModel="" t={t} />);
    expect(screen.getByRole("combobox", { name: "Vector store" }).textContent).toBe("SQLite");
    expect(screen.getByRole("combobox", { name: "Embedding model" }).textContent).toBe("Bekko Embedding A8M");

    rerender(<KnowledgeStackPanel manager={manager} embedModel="nomic-embed-text" t={t} />);
    expect(screen.getByRole("combobox", { name: "Embedding model" }).textContent).toBe("nomic-embed-text");
  });
});
