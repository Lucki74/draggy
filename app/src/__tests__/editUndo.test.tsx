// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import WorkBlock from "../chat/WorkBlock";
import type { SearchStep } from "../types";

afterEach(cleanup);

const t = (key: string) => key;
const edit: SearchStep = {
  id: "e",
  type: "edit_file",
  content: "Edited **a.ts**",
  isComplete: true,
  filepath: "/p/a.ts",
  checkpointId: 7,
  before: "a\n",
  after: "b\n",
};

describe("an edited file's card", () => {
  it("offers Undo for its checkpoint", () => {
    const onRevert = vi.fn();
    render(<WorkBlock step={edit} onRevert={onRevert} t={t} />);
    fireEvent.click(screen.getByText("undoChange"));
    expect(onRevert).toHaveBeenCalledWith(7);
  });

  it("shows the change as undone once reverted", () => {
    render(<WorkBlock step={edit} onRevert={vi.fn()} isReverted t={t} />);
    expect((screen.getByText("changeUndone") as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("a written file's row", () => {
  it("offers Undo when the write left no diff", () => {
    const onRevert = vi.fn();
    const written: SearchStep = { id: "w", type: "edit_file", content: "Created **b.txt**", isComplete: true, filepath: "/p/b.txt", checkpointId: 9, change: "created" };
    render(<WorkBlock step={written} onRevert={onRevert} t={t} />);
    fireEvent.click(screen.getByText("undoChange"));
    expect(onRevert).toHaveBeenCalledWith(9);
  });
});
