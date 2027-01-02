// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { sameGeneration } from "../app/useChatGeneration";
import { defaultSettings } from "../app/settings";
import PersonaPicker from "../chat/PersonaPicker";
import {
  applyPersona,
  applyPersonaToEnvironment,
  personaIdOf,
  personaOf,
  sanitizePersonas,
  setPendingPersona,
  takePendingPersona,
  talkSettings,
} from "../chat/personas";
import PersonasGroup from "../settings/PersonasGroup";
import type { ToolEnvironment } from "../tools/registry";
import type { ChatSession, Persona } from "../types";

const t = (key: string) => key;
const tutor: Persona = { id: "p1", name: "Tutor", instructions: "Teach.", model: "m:1b", voice: "M2", toolsOff: ["web", "memory"] };
const settings = { ...defaultSettings, customInstructions: ["Be brief."], personas: [tutor] };
const chat = (personaId?: string) => ({ id: "c", generation: personaId === undefined ? null : { personaId } }) as ChatSession;

afterEach(cleanup);

describe("personas", () => {
  it("drops broken saved entries and unknown tools", () => {
    expect(sanitizePersonas("x")).toEqual([]);
    expect(sanitizePersonas([null, { name: "no id" }, { id: "a", name: 3, toolsOff: ["web", "shell"] }])).toEqual([
      { id: "a", name: "", instructions: "", model: "", voice: "", toolsOff: ["web"] },
    ]);
  });

  it("lays instructions, voice and switched off tools over the settings", () => {
    const applied = applyPersona(settings, tutor);
    expect(applied.customInstructions).toEqual(["Be brief.", "Teach."]);
    expect(applied.neuralVoice).toBe("M2");
    expect(applied.webMode).toBe("off");
    expect(applied.memoryEnabled).toBe(false);
    expect(applied.libraryEnabled).toBe(true);
    expect(applyPersona(settings, undefined)).toBe(settings);
  });

  it("switches the environment's tools off and never on", () => {
    const environment = { webMode: "on", browserActions: true, libraryReady: false, memory: true } as ToolEnvironment;
    expect(applyPersonaToEnvironment(environment, tutor)).toEqual({ webMode: "off", browserActions: true, libraryReady: false, memory: false });
  });

  it("keeps a pick until the chat exists, then on the chat", () => {
    setPendingPersona("c", "p1");
    expect(personaOf(settings, "c", undefined)).toBe(tutor);
    expect(takePendingPersona("c")).toEqual({ personaId: "p1" });
    expect(personaIdOf("c", undefined)).toBe("");
    expect(personaOf(settings, "c", chat("p1"))).toBe(tutor);
    expect(personaOf(settings, "c", chat("deleted"))).toBeUndefined();
    expect(sameGeneration({}, { personaId: "p1" })).toBe(false);
  });

  it("gives Talk the persona's voice and model", () => {
    const talk = talkSettings(settings, "c", chat("p1"));
    expect([talk.neuralVoice, talk.voiceModel]).toEqual(["M2", "m:1b"]);
    expect(talkSettings(settings, "c", chat(""))).toBe(settings);
  });

  it("picks a persona from the menu", () => {
    const onPick = vi.fn();
    render(<PersonaPicker personas={[tutor]} activeId="" onPick={onPick} t={t} />);
    fireEvent.click(screen.getByRole("button", { name: /persona/ }));
    fireEvent.click(screen.getByText("Tutor"));
    expect(onPick).toHaveBeenCalledWith("p1");
  });

  it("adds, edits and removes personas in settings", () => {
    const onChange = vi.fn();
    render(<PersonasGroup personas={[tutor]} onChange={onChange} models={[]} t={t} />);
    fireEvent.click(screen.getByText("personaAdd"));
    expect(onChange.mock.lastCall![0]).toHaveLength(2);
    fireEvent.change(screen.getByLabelText("personaName"), { target: { value: "Coach" } });
    expect(onChange.mock.lastCall![0][0].name).toBe("Coach");
    fireEvent.click(screen.getByText("remove"));
    expect(onChange.mock.lastCall![0]).toEqual([]);
  });
});
