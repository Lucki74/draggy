// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { cellPrompt, planBatch } from "../images/imageBatch";
import { ImageBatchDialog } from "../chat/ImageBatchDialog";

afterEach(() => {
  cleanup();
  delete (window as { draggy?: unknown }).draggy;
});

describe("planBatch", () => {
  it("crosses prompts with styles and shares the seeds", () => {
    const plan = planBatch("a fox\n\na cat", "ink\noil", "1, 2 2")!;
    expect(plan.rows.map(cellPrompt)).toEqual(["a fox, ink", "a fox, oil", "a cat, ink", "a cat, oil"]);
    expect(plan.seeds).toEqual([1, 2]);
  });

  it("picks one seed when none is given", () => {
    expect(planBatch("a fox", "", " ", () => 7)).toEqual({ rows: [{ prompt: "a fox", style: "" }], seeds: [7] });
  });

  it("refuses an empty prompt or a seed that is not a number", () => {
    expect(planBatch(" ", "ink", "1")).toBeNull();
    expect(planBatch("a fox", "", "1, x")).toBeNull();
  });
});

function engine(generate: (request: { prompt: string; seed: number }) => unknown) {
  const spy = vi.fn(async (request) => generate(request));
  (window as unknown as { draggy: unknown }).draggy = { sd: { generate: spy, cancel: vi.fn(async () => {}), onProgress: () => () => {} } };
  return spy;
}

const show = () => render(<ImageBatchDialog recipe={{ prompt: "a fox", seed: 5, width: 512, height: 512 }} onClose={() => {}} t={(key) => key} />);

describe("ImageBatchDialog", () => {
  it("draws every cell in order and fills the grid", async () => {
    const generate = engine(({ seed }) => ({ success: true, filename: `${seed}.png` }));
    show();
    fireEvent.change(screen.getByLabelText("imageBatchSeeds"), { target: { value: "5, 6" } });
    fireEvent.click(screen.getByRole("button", { name: /imageBatchRun/ }));
    await waitFor(() => expect(screen.getAllByRole("img")).toHaveLength(2));
    expect(generate.mock.calls.map(([request]) => [request.prompt, request.seed, request.width])).toEqual([
      ["a fox", 5, 512],
      ["a fox", 6, 512],
    ]);
  });

  it("stops at the first failure", async () => {
    const generate = engine(() => ({ success: false, code: "E_FAILED", error: "boom" }));
    show();
    fireEvent.change(screen.getByLabelText("imageBatchSeeds"), { target: { value: "1 2 3" } });
    fireEvent.click(screen.getByRole("button", { name: /imageBatchRun/ }));
    await screen.findByRole("alert");
    expect(generate).toHaveBeenCalledTimes(1);
  });

  it("sends no seed to a cloud model", async () => {
    const generate = engine(() => ({ success: true, filename: "cloud.png" }));
    (window as unknown as { draggy: { sd: { status: () => Promise<unknown> } } }).draggy.sd.status = async () => ({ cloud: true });
    show();
    await waitFor(() => expect(screen.queryByLabelText("imageBatchSeeds")).toBeNull());
    fireEvent.click(screen.getByRole("button", { name: /imageBatchRun/ }));
    await waitFor(() => expect(screen.getAllByRole("img")).toHaveLength(1));
    expect(generate.mock.calls[0][0].seed).toBeUndefined();
  });

  it("will not run more than the limit", () => {
    show();
    fireEvent.change(screen.getByLabelText("imageBatchSeeds"), { target: { value: Array.from({ length: 17 }, (_, i) => i).join(" ") } });
    expect((screen.getByRole("button", { name: /imageBatchRun/ }) as HTMLButtonElement).disabled).toBe(true);
  });
});
