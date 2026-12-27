// @vitest-environment jsdom
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Transcript } from "../chat/Transcript";
import { editAt, MAX_VERSIONS, switchAt } from "../agent/turnHistory";
import { projectMessage } from "../remote/host";
import { translations } from "../translations";
import type { AppSettings, Attachment, ChatSession, Message } from "../types";

/** An edited question keeps its earlier wordings behind the arrows, and all of its bubble goes back with them. */

afterEach(cleanup);

const t = (key: string) => translations.en[key] || key;
const file = (name: string): Attachment => ({ name, type: "text/plain", content: `text of ${name}` });
const reply = (content: string): Message => ({ id: `reply to ${content}`, role: "assistant", content });
const trip: Message[] = [{ id: "u1", role: "user", content: "Plan a week in Portugal" }, reply("Seven days: Lisbon, Porto, the coast.")];

/** The chat with the app's own editing and switching behind it. An edit is answered at once. */
function Chat({ start, copy, view }: { start: Message[]; copy: (text: string) => void; view: (message: Message) => Message }) {
  const [messages, setMessages] = useState(start);
  const chat: ChatSession = { id: "c", title: "Trip", updatedAt: 0, isGenerating: false, messages: messages.map(view) };
  return (
    <Transcript
      chat={chat}
      copiedIndex={null}
      settings={{ language: "en" } as AppSettings}
      onRegenerate={() => {}}
      onSwitchVersion={(index, version) => setMessages((now) => switchAt(now, index, version))}
      onEditMessage={(index, content) => setMessages((now) => [...editAt(now, index, content)!, reply(`Answer to: ${content}`)])}
      copyToClipboard={async (text) => copy(text)}
      t={t}
    />
  );
}

function open(start: Message[], view: (message: Message) => Message = (message) => message) {
  const copy = vi.fn();
  render(<Chat start={start} copy={copy} view={view} />);
  return copy;
}

const click = (name: string) => fireEvent.click(screen.getAllByRole("button", { name })[0]);
const shows = (text: string) => screen.queryByText(text) !== null;

function edit(content: string) {
  click("Edit");
  fireEvent.change(screen.getByRole("textbox", { name: "Edit" }), { target: { value: content } });
  fireEvent.click(screen.getByRole("button", { name: /^(Save|Send)$/ }));
}

describe("the earlier wording of an edited question", () => {
  it("comes back with its answer, and the new one again with the arrow forward", () => {
    open(trip);
    edit("Plan three days in Lisbon");
    expect(shows("Plan three days in Lisbon")).toBe(true);

    click("Previous version");
    expect(shows("Plan a week in Portugal")).toBe(true);
    expect(shows("Seven days: Lisbon, Porto, the coast.")).toBe(true);
    expect(shows("Plan three days in Lisbon")).toBe(false);

    click("Next version");
    expect(shows("Plan three days in Lisbon")).toBe(true);
    expect(shows("Answer to: Plan three days in Lisbon")).toBe(true);
    expect(shows("Plan a week in Portugal")).toBe(false);
  });

  it("is what Copy copies and what Edit opens with", () => {
    const copy = open(trip);
    edit("Plan three days in Lisbon");
    click("Previous version");
    click("Copy");
    expect(copy).toHaveBeenLastCalledWith("Plan a week in Portugal");
    click("Edit");
    expect((screen.getByRole("textbox", { name: "Edit" }) as HTMLTextAreaElement).value).toBe("Plan a week in Portugal");
    click("Cancel");

    click("Next version");
    click("Copy");
    expect(copy).toHaveBeenLastCalledWith("Plan three days in Lisbon");
  });

  it("has its own attachments, also when the newest wording has none", () => {
    const [question, answer] = trip;
    const edited = editAt([{ ...question, attachments: [file("flights.txt")] }, answer], 0, "Plan three days in Lisbon")!;
    delete edited[0].attachments;
    open([...edited, reply("Three days.")]);
    expect(shows("flights.txt")).toBe(false);

    click("Previous version");
    expect(shows("flights.txt")).toBe(true);
    click("Next version");
    expect(shows("flights.txt")).toBe(false);
  });

  it("shows a command as it was typed, and an edit of it as it was written", () => {
    const copy = open([{ id: "u1", role: "user", content: "Review the code in src", typedText: "/review src" }, reply("Fine.")]);
    expect(shows("/review src")).toBe(true);
    edit("Review only the tests");
    expect(shows("Review only the tests")).toBe(true);
    expect(shows("/review src")).toBe(false);
    click("Copy");
    expect(copy).toHaveBeenLastCalledWith("Review only the tests");

    click("Previous version");
    expect(shows("/review src")).toBe(true);
  });

  it("does not pass a later wording off as the command once the first wording was dropped", () => {
    let messages: Message[] = [{ id: "u1", role: "user", content: "Review the code in src", typedText: "/review src" }];
    for (let round = 1; round <= MAX_VERSIONS + 1; round++) messages = editAt(messages, 0, `Wording ${round}`)!;
    open(switchAt(messages, 0, 0));
    expect(shows("Wording 1")).toBe(true);
    expect(shows("/review src")).toBe(false);
  });

  it("comes back on the phone's page too", () => {
    open(trip, projectMessage);
    edit("Plan three days in Lisbon");
    click("Previous version");
    expect(shows("Plan a week in Portugal")).toBe(true);
    expect(shows("Plan three days in Lisbon")).toBe(false);
    click("Next version");
    expect(shows("Plan three days in Lisbon")).toBe(true);
  });
});
