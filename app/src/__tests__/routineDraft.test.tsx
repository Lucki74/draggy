// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import RoutinesPage from "../settings/RoutinesPage";
import { parseRoutineDraft } from "../routines/draft";
import { parseSchedule } from "../routines/schedule";
import type { AppSettings, Workspace } from "../types";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const reply = { name: "Mail summary", prompt: "Summarise my new mail.", schedule: "every weekday at 8:00" };

describe("routine from a sentence", () => {
  it("reads a reply wrapped in thinking and a fence", () => {
    expect(parseRoutineDraft(`<think>{}</think>\n\`\`\`json\n${JSON.stringify(reply)}\n\`\`\``)).toEqual(reply);
    expect(parseSchedule(reply.schedule).ok).toBe(true);
    expect(parseRoutineDraft("I cannot do that.")).toBeNull();
    expect(parseRoutineDraft('{"name":"x"}')).toBeNull();
  });

  it("fills the form for review and saves only when asked", async () => {
    const body = JSON.stringify({ choices: [{ message: { content: JSON.stringify(reply) } }] });
    vi.stubGlobal("fetch", vi.fn(async () => new Response(body)));
    const onUpdate = vi.fn();
    render(
      <RoutinesPage
        settings={{ routines: [] } as unknown as AppSettings}
        onUpdate={onUpdate}
        workspaces={[{ id: "chat", name: "Chat" } as unknown as Workspace]}
        model="local-model"
        onRunNow={() => undefined}
        onOpenChat={() => undefined}
        t={(key) => key}
      />,
    );
    fireEvent.change(screen.getByLabelText("routineDescribe"), { target: { value: "sum up my mail on work mornings" } });
    fireEvent.click(screen.getByText("routineDraft"));
    expect(await screen.findByDisplayValue(reply.prompt)).toBeTruthy();
    expect(onUpdate).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("routineSave"));
    expect(onUpdate.mock.calls[0][0].routines[0]).toMatchObject({ name: reply.name, cron: "0 8 * * 1-5" });
  });
});
