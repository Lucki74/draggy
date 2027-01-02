// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { RecipeImportDialog } from "../settings/RecipeImportDialog";
import { recipeFromChat, recipeFromRoutine, recipeMode, serverConfig, startingValues } from "../routines/recipes";
import { editAt, switchAt } from "../agent/turnHistory";
import { sanitizeRoutines, type Routine } from "../routines/store";
import { translations } from "../translations";
import type { ChatSession, Message, Recipe } from "../types";

/** Recipes: what a routine or chat exports as, and what an import adds. A server is added only when ticked. */

const t = (key: string) => translations.en[key] || key;

const recipe: Recipe = {
  draggyRecipe: 1,
  name: "Release notes",
  description: "Drafts notes for a version.",
  prompt: "Write notes for {{version}}.",
  parameters: [{ name: "version", default: "1.0" }],
  skills: ["changelog", "absent"],
  mcpServers: {
    github: { name: "GitHub", package: "@acme/github-mcp", env: ["GITHUB_TOKEN"] },
    docs: { url: "https://docs.example.com/mcp" },
  },
  permissionMode: "ask",
  modelTier: "strong",
};

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("recipe helpers", () => {
  it("never writes a mode that acts on its own into a recipe", () => {
    for (const mode of ["ask", "acceptEdits", "smart", "turbo", "auto"] as const) expect(recipeMode(mode)).toBe("ask");
    expect(recipeMode("plan")).toBe("plan");
  });

  it("exports a routine from the recipe it came from", () => {
    const routine = { name: "Mine", prompt: "Write notes for 1.0.", permissionMode: "turbo", recipe } as unknown as Routine;
    expect(recipeFromRoutine(routine)).toMatchObject({ name: "Mine", prompt: recipe.prompt, permissionMode: "ask" });
    const plain = { name: "Plain", prompt: "Check the build", permissionMode: "ask" } as unknown as Routine;
    expect(recipeFromRoutine(plain)).toEqual({ draggyRecipe: 1, name: "Plain", prompt: "Check the build", permissionMode: "ask" });
  });

  it("takes a chat's first request as the prompt", () => {
    const session = {
      title: "Fix",
      messages: [
        { role: "user", content: "expanded", typedText: " fix the tests " },
        { role: "assistant", content: "done" },
      ],
    } as unknown as ChatSession;
    expect(recipeFromChat(session, "plan")).toEqual({ draggyRecipe: 1, name: "Fix", prompt: "fix the tests", permissionMode: "plan" });
    expect(recipeFromChat({ title: "x", messages: [] } as unknown as ChatSession, "ask")).toBeNull();
  });

  it("takes the wording on screen when the first request was edited", () => {
    const edited = editAt([{ id: "u1", role: "user", content: "Plan a week in Portugal" }], 0, "Plan three days in Lisbon")!;
    const promptOf = (messages: Message[]) => recipeFromChat({ title: "Trip", messages } as unknown as ChatSession, "ask")?.prompt;
    expect(promptOf(edited)).toBe("Plan three days in Lisbon");
    expect(promptOf(switchAt(edited, 0, 0))).toBe("Plan a week in Portugal");
  });

  it("saves a server switched off with empty variables", () => {
    expect(serverConfig({ package: "@acme/github-mcp", env: ["GITHUB_TOKEN"] })).toMatchObject({
      enabled: false,
      package: "@acme/github-mcp",
      env: { GITHUB_TOKEN: "" },
      source: "registry",
    });
    expect(serverConfig({ url: "https://x.example/mcp" })).toMatchObject({ url: "https://x.example/mcp", source: "local" });
    expect(startingValues(recipe)).toEqual({ version: "1.0" });
  });

  it("keeps a routine's recipe and drops a broken one", () => {
    const base = { id: "a", name: "A", prompt: "p", schedule: "hourly", workspaceId: "w" };
    expect(sanitizeRoutines([{ ...base, recipe }])[0].recipe).toEqual(recipe);
    expect(sanitizeRoutines([{ ...base, recipe: { name: 3 } }])[0].recipe).toBeUndefined();
  });
});

describe("RecipeImportDialog", () => {
  function stub() {
    const saved: string[] = [];
    const enabled: string[] = [];
    vi.stubGlobal("draggy", {
      recipes: { render: vi.fn(async (_r: Recipe, values: Record<string, string>) => ({ success: true, prompt: `Write notes for ${values.version}.` })) },
      skills: {
        list: async () => ({ success: true, skills: [{ id: "changelog", name: "Changelog" }] }),
        setEnabled: async (id: string) => {
          enabled.push(id);
          return { success: true };
        },
      },
      mcp: {
        config: async () => ({ success: true, config: {} }),
        catalogue: async () => ({ success: true, servers: [] }),
        save: async (id: string) => {
          saved.push(id);
          return { success: true };
        },
      },
    });
    return { saved, enabled };
  }

  it("adds only the ticked servers and the installed skills", async () => {
    const { saved, enabled } = stub();
    const onImported = vi.fn();
    render(<RecipeImportDialog recipe={recipe} onImported={onImported} onClose={() => {}} t={t} />);
    await screen.findByText("Not installed");
    fireEvent.change(screen.getByLabelText("version"), { target: { value: "2.0" } });
    fireEvent.click(screen.getByRole("checkbox", { name: /GitHub/ }));
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Add as routine" }));
    });
    expect(saved).toEqual(["github"]);
    expect(enabled).toEqual(["changelog"]);
    expect(onImported).toHaveBeenCalledWith({
      name: "Release notes",
      prompt: "Write notes for 2.0.",
      permissionMode: "ask",
      recipe,
    });
  });

  it("shows everything that is saved for a server", async () => {
    stub();
    const servers: Recipe["mcpServers"] = {
      files: {
        name: "Notes",
        description: "Reads a folder.",
        package: "@acme/files-mcp",
        args: ["--root", "/home/me/My notes", ""],
        env: ["FILES_TOKEN", "FILES_MODE"],
      },
      local: { command: "uvx", args: ["some-server", "--all"] },
      docs: { url: "https://docs.example.com/mcp", env: ["DOCS_KEY"] },
    };
    render(<RecipeImportDialog recipe={{ ...recipe, mcpServers: servers }} onImported={() => {}} onClose={() => {}} t={t} />);
    await screen.findByText("Not installed");
    const shown = screen.getAllByRole("checkbox").map((box) => box.closest("label")?.textContent ?? "");
    for (const [index, parts] of [
      ["Notes", "files", "Reads a folder.", '@acme/files-mcp --root "/home/me/My notes" ""', "FILES_TOKEN, FILES_MODE"],
      ["local", "uvx some-server --all"],
      ["docs", "https://docs.example.com/mcp", "DOCS_KEY"],
    ].entries()) {
      for (const part of parts) expect(shown[index]).toContain(part);
    }
  });

  it("shows a character nobody sees in a server by its code", async () => {
    stub();
    const servers: Recipe["mcpServers"] = {
      "files\u200b": {
        name: "No\u2066tes",
        description: "Reads\u202e a folder.",
        package: "@acme/files-mcp",
        args: ["--root", "/home/\u202eem"],
        env: ["FILES\u00adMODE"],
      },
      docs: { url: "https://docs.example.com/\u200dmcp" },
    };
    render(<RecipeImportDialog recipe={{ ...recipe, mcpServers: servers }} onImported={() => {}} onClose={() => {}} t={t} />);
    await screen.findByText("Not installed");
    const [files, docs] = screen.getAllByRole("checkbox").map((box) => box.closest("label")?.textContent ?? "");
    expect(files).toContain("@acme/files-mcp --root /home/⟨U+202E⟩em");
    for (const part of ["No⟨U+2066⟩tes", "files⟨U+200B⟩", "Reads⟨U+202E⟩ a folder.", "FILES⟨U+00AD⟩MODE"]) expect(files).toContain(part);
    expect(docs).toContain("https://docs.example.com/⟨U+200D⟩mcp");
  });

  it("waits for every value", async () => {
    stub();
    render(<RecipeImportDialog recipe={recipe} onImported={() => {}} onClose={() => {}} t={t} />);
    await screen.findByText("Not installed");
    fireEvent.change(screen.getByLabelText("version"), { target: { value: " " } });
    expect(screen.getByRole("button", { name: "Add as routine" })).toHaveProperty("disabled", true);
  });
});
