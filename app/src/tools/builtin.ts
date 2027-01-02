import type { ToolSpec } from "./registry";
import { registerTools } from "./registry";
import { toolFlags } from "../agent/permissions";
import { BROWSER_TOOLS } from "./browserTools";
import { api, WEB_TOOLS } from "./webTools";

const createFile: ToolSpec = {
  name: "create_file",
  annotations: toolFlags({ sandboxed: true }),
  group: "files",
  description: "Create a file for the user and save it to disk.",
  parameters: {
    filename: {
      type: "string",
      description:
        "File name with extension, for example report.docx or notes.md. Executable and script extensions are refused.",
    },
    content: {
      type: "string",
      description:
        "File body. Markdown or HTML for .docx, .pptx, .xlsx, and .pdf (use HTML for custom styling like colors, sizes, column widths), raw code otherwise.",
    },
  },
  required: ["filename", "content"],
  mayBeEmpty: ["content"],
  usage:
    '{"filename": "report.docx", "content": "# Title\\n\\nBody"} → writes a file the user can open',
  // Chat makes files for the user; Code writes into the project with write_file instead.
  available: (environment) => !environment.hasFolder,
  run: async (args, ctx) => {
    const filename = String(args.filename);
    const content = String(args.content);
    const existing = ctx.findStep?.((s) => s.type === "create_file" && !s.isComplete);
    const stepId = existing ? existing.id : ctx.newId();

    if (!existing) {
      ctx.pushStep({
        id: stepId,
        type: "create_file",
        content: `${ctx.t("creatingFile")} **${filename}**`,
        isComplete: false,
        filename,
        fileContent: content,
        filepath: "",
      });
    } else {
      ctx.patchStep(stepId, {
        filename,
        fileContent: content,
        content: `${ctx.t("creatingFile")} **${filename}**`,
      });
    }

    // A chat with a folder keeps its files there, beside the commands that use them.
    const chatDir = ctx.environment?.chatFolder && ctx.chatId ? ctx.chatId : null;
    const result = chatDir ? await api()?.createFile(filename, content, chatDir) : await api()?.createFile(filename, content);


    if (!result?.success) {
      ctx.patchStep(stepId, {
        content: `${ctx.t("createFileFailed")} **${filename}**`,
        isComplete: true,
        type: "error",
        reason: result?.error,
      });
      ctx.syncSteps();
      return `TOOL RESULT (create_file): Failed to create file: ${result?.error}`;
    }

    ctx.patchStep(stepId, {
      filepath: result.filepath,
      content: `${ctx.t("createdFile")} **${filename}**`,
      isComplete: true,
    });
    ctx.syncSteps();

    const where = chatDir ? " It is in this chat's folder, where run_command runs, so use the bare file name there." : "";
    return `TOOL RESULT (create_file): Saved to ${result.filepath}.${where} Mention the file in your reply so the user knows it was created.`;
  },
};

const searchLibrary: ToolSpec = {
  name: "search_library",
  annotations: toolFlags({ readOnly: true, idempotent: true }),
  group: "library",
  description:
    "Search the user's own indexed documents and return the most relevant passages. Use this before searching the web whenever the question could be about the user's own files, notes or projects.",
  parameters: {
    query: {
      type: "string",
      description: "What to look for, phrased as a question or a set of keywords.",
    },
    source: {
      type: "string",
      description:
        "Optional. The name of one indexed folder to search, when the user named one. Leave it out to search everything.",
    },
  },
  required: ["query"],
  usage:
    '{"query": "the deadline in the vendor contract"} → passages from the user\'s own documents',
  available: (environment) => environment.libraryReady,
  run: async (args, ctx) => {
    const query = String(args.query);
    const source = args.source ? String(args.source) : undefined;
    const stepId = ctx.newId();

    ctx.pushStep({
      id: stepId,
      type: "library",
      content: `${ctx.t("searchingLibrary")} **${query}**`,
      isComplete: false,
    });

    const result = await api()?.library.search(query, 6, undefined, {
      source,
      workspaceId: ctx.workspaceId,
    });

    // A folder the user named that is not indexed is worth saying plainly:
    // searching everything instead would quietly answer a different question.
    if (result?.unknownSource) {
      ctx.patchStep(stepId, { isComplete: true, type: "error" });
      ctx.syncSteps();
      return `TOOL RESULT (search_library): There is no indexed folder called "${source}". The folders available are: ${
        result.sources?.join(", ") || "none"
      }. Search again without the source argument, or ask the user which folder they mean.`;
    }

    if (!result?.success) {
      ctx.patchStep(stepId, { isComplete: true, type: "error" });
      ctx.syncSteps();
      return `TOOL RESULT (search_library): Failed - ${result?.error || "the index is unavailable"}.`;
    }

    if (!result.results || result.results.length === 0) {
      ctx.patchStep(stepId, {
        isComplete: true,
        content: `${ctx.t("noLibraryMatches")} **${query}**`,
      });
      ctx.syncSteps();
      return `TOOL RESULT (search_library): Nothing in the user's document library matches "${query}". Say so rather than inventing an answer, and offer to search the web instead.`;
    }

    ctx.patchStep(stepId, {
      isComplete: true,
      content: `${ctx.t("libraryMatches")} **${result.results.length}**: ${query}`,
      libraryHits: result.results.map((hit) => ({
        name: hit.name,
        path: hit.path,
        score: hit.score,
        ...(typeof hit.id === "number" ? { id: hit.id } : {}),
        ...(typeof hit.line === "number" ? { line: hit.line } : {}),
      })),
    });
    ctx.syncSteps();

    const passages = result.results
      .map(
        (hit, index) =>
          `[Passage #${index + 1}] ${hit.name}${hit.line ? ` (line ${hit.line})` : ""}${hit.heading ? `: ${hit.heading}` : ""}\n${hit.text}`,
      )
      .join("\n\n");

    return `TOOL RESULT (search_library):\n${passages}\n\nAnswer from these passages. Cite each fact with its passage number in brackets, like [1], and name the file it came from. If they do not contain the answer, say so.`;
  },
};

export const BUILTIN_TOOLS: ToolSpec[] = [searchLibrary, ...WEB_TOOLS, ...BROWSER_TOOLS, createFile];

export function registerBuiltinTools(): void {
  registerTools(BUILTIN_TOOLS);
}
