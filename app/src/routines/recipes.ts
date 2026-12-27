import type { ChatSession, McpServerConfig, PermissionMode, Recipe, RecipeServer } from "../types";
import type { Routine } from "./store";
import { shownQuestion } from "../chat/shownQuestion";

/** The mode a recipe may carry. Turbo and Auto are never written into a file someone else will run. */
export function recipeMode(mode: PermissionMode): NonNullable<Recipe["permissionMode"]> {
  return mode === "plan" || mode === "ask" ? mode : "acceptEdits";
}

/** A routine as a recipe: the one it came from when there is one, else its prompt and mode. */
export function recipeFromRoutine(routine: Routine): Recipe {
  if (routine.recipe) return { ...routine.recipe, name: routine.name, permissionMode: recipeMode(routine.permissionMode) };
  return { draggyRecipe: 1, name: routine.name, prompt: routine.prompt, permissionMode: recipeMode(routine.permissionMode) };
}

/** A chat as a recipe: its first request becomes the prompt, in the mode the chat's project runs in. */
export function recipeFromChat(session: ChatSession, mode: PermissionMode): Recipe | null {
  const first = session.messages.find((message) => message.role === "user");
  const question = first && shownQuestion(first);
  const prompt = (question?.typedText ?? question?.content ?? "").trim();
  if (!prompt) return null;
  return { draggyRecipe: 1, name: session.title.trim() || "Recipe", prompt, permissionMode: recipeMode(mode) };
}

/** The config an imported server is saved with: switched off until the user fills its variables. */
export function serverConfig(server: RecipeServer): McpServerConfig {
  const config: McpServerConfig = {
    enabled: false,
    env: Object.fromEntries((server.env ?? []).map((name) => [name, ""])),
    arguments: {},
    source: server.package ? "registry" : "local",
  };
  if (server.name) config.name = server.name;
  if (server.description) config.description = server.description;
  if (server.package) config.package = server.package;
  else if (server.command) {
    config.command = server.command;
    config.args = server.args ?? [];
  } else if (server.url) config.url = server.url;
  if (server.package && server.args?.length) config.args = server.args;
  return config;
}

/** The values each parameter starts with in the import dialog. */
export function startingValues(recipe: Recipe): Record<string, string> {
  return Object.fromEntries((recipe.parameters ?? []).map((parameter) => [parameter.name, parameter.default ?? ""]));
}
