// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import PlanPanel from "../plan/PlanPanel";
import { parsePlan } from "../plan/plan";
import { translations } from "../translations";

/** The panel steers the plan: the user changes it and the loop is told. Every control returns a new
 * list instead of editing the one it got. */

const t = (key: string) => translations.en[key] || key;

const ITEMS = parsePlan("[x] Read it\n[>] Change it\n[ ] Test it");

afterEach(cleanup);

function panel(overrides: Partial<React.ComponentProps<typeof PlanPanel>> = {}) {
  const onChange = vi.fn();
  const onContinue = vi.fn();

  render(
    <PlanPanel
      chatId="one"
      items={ITEMS}
      onChange={onChange}
      onContinue={onContinue}
      running={false}
      t={t}
      {...overrides}
    />,
  );

  return { onChange, onContinue };
}

describe("what it shows", () => {
  it("lists every step", () => {
    panel();

    expect(screen.getByDisplayValue("Read it")).toBeTruthy();
    expect(screen.getByDisplayValue("Change it")).toBeTruthy();
    expect(screen.getByDisplayValue("Test it")).toBeTruthy();
  });

  it("counts what is done", () => {
    panel();

    expect(screen.getByText("1 of 3")).toBeTruthy();
  });
});

describe("the user steering it", () => {
  it("leaves the Enter that confirms a Japanese or Chinese word to the step's text", () => {
    const { onChange } = panel();
    const field = screen.getByDisplayValue("Test it");
    act(() => field.focus());
    fireEvent.change(field, { target: { value: "テスト" } });
    fireEvent.keyDown(field, { key: "Enter", keyCode: 229 });
    expect(document.activeElement).toBe(field);
    expect(onChange).not.toHaveBeenCalled();
    fireEvent.keyDown(field, { key: "Enter" });
    expect(onChange).toHaveBeenCalledOnce();
  });

  it("says that a plan of 20 steps is full instead of ignoring the next one", () => {
    panel({ items: parsePlan(Array.from({ length: 20 }, (_, at) => `[ ] Step ${at}`).join("\n")) });
    const field = screen.getByRole("textbox", { name: "Add a step" }) as HTMLInputElement;
    expect(field.disabled).toBe(true);
    expect(field.placeholder).toBe("A plan holds up to 20 steps");
  });

  it("keeps the Escape that leaves a step from stopping the answer", () => {
    const { onChange } = panel({ running: true });
    const stop = vi.fn();
    document.addEventListener("keydown", stop);
    const field = screen.getByDisplayValue("Test it");
    fireEvent.change(field, { target: { value: "Test it twice" } });
    fireEvent.keyDown(field, { key: "Escape" });
    document.removeEventListener("keydown", stop);
    expect(stop).not.toHaveBeenCalled();
    expect(screen.getByDisplayValue("Test it")).toBeTruthy();
    expect(onChange).not.toHaveBeenCalled();
  });

  it("ticks a step off", () => {
    const { onChange } = panel();

    act(() => screen.getByRole("button", { name: "Test it, To do" }).click());

    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange.mock.calls[0][0][2].status).toBe("done");
  });

  it("takes a step out", () => {
    const { onChange } = panel();

    act(() => screen.getAllByRole("button", { name: "Remove step" })[0].click());

    expect(onChange.mock.calls[0][0].map((item: { text: string }) => item.text)).toEqual(
      ["Change it", "Test it"],
    );
  });

  it("moves one up", () => {
    const { onChange } = panel();

    act(() => screen.getAllByRole("button", { name: "Move up" })[1].click());

    expect(onChange.mock.calls[0][0][0].text).toBe("Change it");
  });

  it("adds one at the end", () => {
    const { onChange } = panel();

    const input = screen.getByRole("textbox", { name: "Add a step" });
    fireEvent.change(input, { target: { value: "Ship it" } });
    act(() => screen.getByRole("button", { name: "Add a step" }).click());

    expect(onChange.mock.calls[0][0]).toHaveLength(4);
    expect(onChange.mock.calls[0][0][3].text).toBe("Ship it");
  });

  it("never changes the list it was handed", () => {
    const before = JSON.stringify(ITEMS);
    const { onChange } = panel();

    act(() => screen.getAllByRole("button", { name: "Remove step" })[0].click());

    expect(onChange).toHaveBeenCalled();
    expect(JSON.stringify(ITEMS)).toBe(before);
  });
});

describe("picking an unfinished plan back up", () => {
  it("offers to carry on when nothing is running", () => {
    const { onContinue } = panel();

    act(() => screen.getByRole("button", { name: /carry on/i }).click());

    expect(onContinue).toHaveBeenCalled();
  });

  it("says nothing while the model is still working", () => {
    panel({ running: true });

    expect(screen.queryByRole("button", { name: /carry on/i })).toBeNull();
  });

  it("says nothing once every step is done", () => {
    panel({ items: parsePlan("[x] Read it\n[x] Change it") });

    expect(screen.queryByRole("button", { name: /carry on/i })).toBeNull();
  });
});

describe("rewording a step", () => {
  it("commits the new text when the field loses focus", () => {
    const { onChange } = panel();

    const field = screen.getByDisplayValue("Test it");
    fireEvent.change(field, { target: { value: "Test it twice" } });
    fireEvent.blur(field);

    expect(onChange.mock.calls[0][0][2].text).toBe("Test it twice");
  });

  it("keeps the old text when the field is emptied", () => {
    const { onChange } = panel();

    const field = screen.getByDisplayValue("Test it");
    fireEvent.change(field, { target: { value: "  " } });
    fireEvent.blur(field);

    expect(onChange).not.toHaveBeenCalled();
    expect(screen.getByDisplayValue("Test it")).toBeTruthy();
  });
});

describe("rewording a step while the model changes the plan", () => {
  const field = (text: string) => screen.getByDisplayValue<HTMLInputElement>(text);
  const addField = () => screen.getByRole<HTMLInputElement>("textbox", { name: "Add a step" });

  /** The panel with a chat behind it. The model writes a plan as a checklist, as its tool does. */
  function chat(chatId = "one") {
    let items = ITEMS;
    const onChange = vi.fn((next: typeof ITEMS) => {
      items = next;
      draw();
    });
    const element = () => <PlanPanel chatId={chatId} items={items} onChange={onChange} running t={t} />;
    const view = render(element());
    const draw = () => view.rerender(element());
    return {
      onChange,
      steps: () => items.map((item) => item.text),
      modelWrites: (plan: string) => {
        items = parsePlan(plan);
        draw();
      },
      goTo: (id: string, plan: string) => {
        chatId = id;
        items = parsePlan(plan);
        draw();
      },
    };
  }

  /** Types over "Change it" and stays in the field. */
  function typing() {
    const input = field("Change it");
    act(() => input.focus());
    fireEvent.change(input, { target: { value: "Change it by hand" } });
    return input;
  }

  it.each([
    ["rewords it", "[x] Read it\n[>] Change the port\n[ ] Test it", ["Read it", "Change it by hand", "Test it"]],
    ["adds one above it", "[x] Read it\n[>] Back it up\n[ ] Change it\n[ ] Test it", ["Read it", "Back it up", "Change it by hand", "Test it"]],
    ["removes the one above it", "[>] Change it\n[ ] Test it", ["Change it by hand", "Test it"]],
    ["ticks it off", "[x] Read it\n[x] Change it\n[>] Test it", ["Read it", "Change it by hand", "Test it"]],
  ])("keeps the typed words when the model %s, and puts them in that step", (_name, plan, after) => {
    const { modelWrites, steps } = chat();
    const input = typing();

    modelWrites(plan);
    expect(field("Change it by hand")).toBe(input);
    expect(document.activeElement).toBe(input);

    fireEvent.keyDown(input, { key: "Enter" });
    expect(steps()).toEqual(after);
  });

  it("hands the typed words to the field for a new step when the model removed the step", () => {
    const { modelWrites, onChange, steps } = chat();
    fireEvent.change(addField(), { target: { value: "Ship it" } });
    const input = typing();

    modelWrites("[x] Read it\n[>] Test it");
    expect(document.activeElement).toBe(input);
    expect(input.value).toBe("Change it by hand");
    expect(screen.getByText("No longer in the plan")).toBeTruthy();

    fireEvent.keyDown(input, { key: "Enter" });
    expect(onChange).not.toHaveBeenCalled();
    expect(steps()).toEqual(["Read it", "Test it"]);
    expect(addField().value).toBe("Ship it Change it by hand");
    expect(screen.queryByText("No longer in the plan")).toBeNull();
  });

  it("shows the model's words in a step that is not being changed", () => {
    const { modelWrites } = chat();
    typing();

    modelWrites("[x] Read it\n[>] Change it\n[ ] Test it twice");
    expect(field("Test it twice")).toBeTruthy();
    expect(screen.queryByDisplayValue("Test it")).toBeNull();
  });

  it("puts nothing in the plan of another chat", () => {
    const { goTo, onChange } = chat();
    const input = typing();

    goTo("two", "[x] Look around\n[>] Change it\n[ ] Clean up");
    expect(screen.queryByDisplayValue("Change it by hand")).toBeNull();
    fireEvent.blur(input);
    expect(onChange).not.toHaveBeenCalled();
    expect(addField().value).toBe("");
  });
});

describe("reviewing a plan in plan mode", () => {
  it("offers Proceed and a comment instead of carrying on", () => {
    const onProceed = vi.fn();
    const onComment = vi.fn();
    panel({ awaitingReview: true, onProceed, onComment });

    expect(screen.queryByRole("button", { name: /carry on/i })).toBeNull();

    fireEvent.change(screen.getByRole("textbox", { name: "Comment on the plan" }), {
      target: { value: "Skip the tests" },
    });
    act(() => screen.getByRole("button", { name: "Send comment" }).click());
    expect(onComment).toHaveBeenCalledWith("Skip the tests");

    act(() => screen.getByRole("button", { name: "Proceed" }).click());
    expect(onProceed).toHaveBeenCalled();
  });

  it("waits while the model is still writing the plan", () => {
    panel({ awaitingReview: true, running: true });

    expect(screen.queryByRole("button", { name: "Proceed" })).toBeNull();
  });
});
