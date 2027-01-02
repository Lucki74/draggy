// @vitest-environment jsdom
import { expect, it, vi } from "vitest";
import { createDraggyApi, type IpcLike } from "../platform/draggyApi";

it("numbers every call about the pane's place, so Rust can drop one that was overtaken", () => {
  const invoke = vi.fn((_channel: string, ..._args: unknown[]) => Promise.resolve({ success: true }));
  const transport: IpcLike = { invoke, send: () => {}, on: () => {}, removeListener: () => {} };
  const { browserPane } = createDraggyApi(transport);
  void browserPane.setVisible(false);
  void browserPane.setBounds({ x: 1, y: 2, width: 3, height: 4 });
  void browserPane.setVisible(true);
  const turn = (number: number) => ({ page: performance.timeOrigin, number });
  expect(invoke.mock.calls).toEqual([
    ["browser-pane:visible", false, turn(1)],
    ["browser-pane:bounds", { x: 1, y: 2, width: 3, height: 4 }, turn(2)],
    ["browser-pane:visible", true, turn(3)],
  ]);
});
