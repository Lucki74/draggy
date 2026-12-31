// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import PromptFillDialog from "../chat/PromptFillDialog";

afterEach(cleanup);

describe("PromptFillDialog", () => {
  it("inserts only once every blank is filled", () => {
    const onInsert = vi.fn();
    render(<PromptFillDialog prompt={{ name: "review", body: "Review {file} for {concern}" }} onInsert={onInsert} onClose={() => {}} t={(key) => key} />);
    const insert = screen.getByRole("button", { name: "promptInsert" });

    fireEvent.change(screen.getByLabelText("file"), { target: { value: "a.ts" } });
    expect((insert as HTMLButtonElement).disabled).toBe(true);

    fireEvent.change(screen.getByLabelText("concern"), { target: { value: "races" } });
    fireEvent.click(insert);
    expect(onInsert).toHaveBeenCalledWith("Review a.ts for races");
  });
});
