import { beforeEach, describe, expect, it, vi } from "vitest";

const { initialize, render } = vi.hoisted(() => ({ initialize: vi.fn(), render: vi.fn() }));

vi.mock("mermaid", () => ({
  default: {
    initialize,
    parse: async () => {},
    render,
  },
}));

import { addGroupBy, renderMermaid } from "../chat/mermaid";

describe("mermaid render with a stubbed library", () => {
  beforeEach(() => {
    render.mockReset();
    render.mockImplementation(async (id: string) => ({
      svg: `<svg id="${id}" viewBox="0 0 10 10"><style>#${id} text{fill:red}</style></svg>`,
    }));
  });

  let seen: ReturnType<typeof initialize> | undefined;
  const firstConfig = () => (seen ??= initialize.mock.calls[0]?.[0]);

  // Runs first: the library is configured once per theme, so only the first render calls initialize.
  it("keeps the classic look and dagre layout, leaving mindmaps on their own", async () => {
    await renderMermaid("flowchart TD\nLookA-->LookB");
    const config = firstConfig();
    expect(config.look).toBe("classic");
    expect(config.layout).toBeUndefined();
    for (const type of ["flowchart", "state", "class", "er", "requirement"]) {
      expect(config[type].layout).toBe("dagre");
    }
  });

  it("keeps flowchart and state nodes as narrow as their labels", () => {
    const config = firstConfig();
    for (const type of ["flowchart", "state"]) {
      expect(config[type]).toMatchObject({ wrappingWidth: 200, minNodeWidth: 0 });
    }
  });

  it("gives the same diagram a distinct SVG id on each render", async () => {
    const source = "flowchart TD\nIdA-->IdB";
    const first = await renderMermaid(source);
    const second = await renderMermaid(source);
    if (!first.ok || !second.ok) throw new Error("render failed");
    const idOf = (svg: string) => /<svg id="([^"]+)"/.exec(svg)?.[1];
    expect(idOf(first.svg)).toBeTruthy();
    expect(idOf(first.svg)).not.toBe(idOf(second.svg));
    const scoped = (svg: string) => svg.includes(`#${idOf(svg)} text`);
    expect(scoped(first.svg) && scoped(second.svg)).toBe(true);
  });

  it("skips the render when the caller is cancelled before it runs", async () => {
    const result = await renderMermaid("flowchart TD\nCancelA-->CancelB", () => true);
    expect(result).toEqual({ ok: false, error: "Render cancelled" });
    expect(render).not.toHaveBeenCalled();
  });

  it("fills in Object.groupBy only where the web view lacks it", () => {
    const old: Parameters<typeof addGroupBy>[0] = {};
    addGroupBy(old);
    expect({ ...old?.groupBy?.([1, 2, 3], (n) => (n % 2 ? "odd" : "even")) }).toEqual({ odd: [1, 3], even: [2] });
    const native = () => ({});
    const current = { groupBy: native };
    addGroupBy(current);
    expect(current.groupBy).toBe(native);
  });
});
