import { useSyncExternalStore } from "react";
import type { ToolEnvironment } from "../tools/registry";
import type { AppSettings, ChatSession, Persona, PersonaTool } from "../types";

/** A persona is a saved bundle a chat can be set to. Its instructions, voice and tools are laid over the
 * settings for that chat's turns. Its model is only picked once, so it can still be changed afterwards. */

export const PERSONA_TOOLS: readonly { id: PersonaTool; label: string }[] = [
  { id: "web", label: "webAccess" },
  { id: "browser", label: "browserActions" },
  { id: "library", label: "library" },
  { id: "memory", label: "memoryPage" },
];

export function sanitizePersonas(value: unknown): Persona[] {
  if (!Array.isArray(value)) return [];
  const text = (field: unknown) => (typeof field === "string" ? field : "");
  return value.flatMap((raw: Partial<Record<keyof Persona, unknown>> | null) => {
    if (!raw || typeof raw.id !== "string" || !raw.id) return [];
    const toolsOff = PERSONA_TOOLS.map((tool) => tool.id).filter((id) => Array.isArray(raw.toolsOff) && raw.toolsOff.includes(id));
    return [{ id: raw.id, name: text(raw.name), instructions: text(raw.instructions), model: text(raw.model), voice: text(raw.voice), toolsOff }];
  });
}

// A chat with no message yet has no session to keep the pick on, so it waits here.
const pending = new Map<string, string>();
const listeners = new Set<() => void>();
let version = 0;

function changed() {
  version++;
  for (const listener of listeners) listener();
}

export function setPendingPersona(chatId: string, personaId: string): void {
  pending.set(chatId, personaId);
  changed();
}

/** The waiting pick, for the session's first saved generation. Removed once taken. */
export function takePendingPersona(chatId: string): { personaId?: string } {
  const personaId = pending.get(chatId);
  if (personaId === undefined) return {};
  pending.delete(chatId);
  changed();
  return { personaId };
}

export function personaIdOf(chatId: string, session: ChatSession | undefined): string {
  return session?.generation?.personaId ?? pending.get(chatId) ?? "";
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** Re-renders the caller when a waiting pick changes. */
export function usePendingPersonas(): number {
  return useSyncExternalStore(subscribe, () => version);
}

/** The chat's persona; undefined when it has none or the one it had was deleted. */
export function personaOf(settings: AppSettings, chatId: string, session: ChatSession | undefined): Persona | undefined {
  const id = personaIdOf(chatId, session);
  return id ? settings.personas?.find((one) => one.id === id) : undefined;
}

/** Turns tools off only: a persona never switches on what the settings have off. */
export function applyPersona<T extends AppSettings>(settings: T, persona: Persona | undefined): T {
  if (!persona) return settings;
  const off = new Set(persona.toolsOff);
  const instructions = persona.instructions.trim();
  return {
    ...settings,
    ...(instructions ? { customInstructions: [...settings.customInstructions, instructions] } : {}),
    ...(persona.voice ? { neuralVoice: persona.voice } : {}),
    ...(off.has("web") ? { webMode: "off" as const } : {}),
    ...(off.has("browser") ? { browserActions: false } : {}),
    ...(off.has("library") ? { libraryEnabled: false } : {}),
    ...(off.has("memory") ? { memoryEnabled: false } : {}),
  };
}

export function applyPersonaToEnvironment(environment: ToolEnvironment, persona: Persona | undefined): ToolEnvironment {
  if (!persona?.toolsOff.length) return environment;
  const off = new Set(persona.toolsOff);
  return {
    ...environment,
    ...(off.has("web") ? { webMode: "off" as const } : {}),
    ...(off.has("browser") ? { browserActions: false } : {}),
    ...(off.has("library") ? { libraryReady: false } : {}),
    ...(off.has("memory") ? { memory: false } : {}),
  };
}

/** Talk takes the persona's voice and model. */
export function talkSettings(settings: AppSettings, chatId: string, session: ChatSession | undefined): AppSettings {
  const persona = personaOf(settings, chatId, session);
  if (!persona) return settings;
  return { ...applyPersona(settings, persona), voiceModel: persona.model || settings.voiceModel };
}
