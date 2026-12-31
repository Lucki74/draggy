import type { ToolEnvironment } from "../tools/registry";
import type { AppSettings, ChatSession } from "../types";

/** A temporary chat lives in React state only: every writer of chat data skips it. */
export const newTemporaryChat = (id: string, title: string, workspaceId?: string): ChatSession => ({
  id,
  title,
  messages: [],
  updatedAt: Date.now(),
  isGenerating: false,
  temporary: true,
  ...(workspaceId ? { workspaceId } : {}),
});

/** No memory, and no tool that could keep something: only the web and questions are left. */
export const temporaryEnvironment = (base: ToolEnvironment): ToolEnvironment => ({
  ...base,
  allowedGroups: ["web", "ask"],
  memory: false,
  researchModelStart: false,
  hasFolder: false,
  projectRoot: undefined,
  chatFolder: false,
  canRunCommands: false,
  commandSandbox: undefined,
  hasSkills: false,
  hasGit: false,
  imageReady: false,
  libraryReady: false,
});

/** Settings override the environment in the agent loop, and hooks would see the messages. */
export const temporarySettings = (settings: AppSettings): AppSettings => ({
  ...settings,
  memoryEnabled: false,
  researchModelStart: false,
  hooks: [],
});
