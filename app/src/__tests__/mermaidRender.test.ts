// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

const { initialize, render } = vi.hoisted(() => ({ initialize: vi.fn(), render: vi.fn() }));

vi.mock("mermaid", () => ({
  default: {
    initialize,
    parse: async () => ({ config: {} }),
    mermaidAPI: { getDiagramFromText: async (text: string) => ({ text, db: {} }) },
    render,
  },
}));

import { addGroupBy, renderMermaid } from "../chat/mermaid";
import { uiText } from "../i18n";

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

  it.each([
    '<image href="https://outside.example/a.png"/>',
    '<rect fill="u&#114;l(https://outside.example/a.svg#b)"/>',
    '<rect style="mask:u\\72 l(https://outside.example/a.png)"/>',
    '<style>rect{mask:&#117;rl(https://outside.example/a.png)}</style>',
    '<use xmlns:xlink="http://www.w3.org/1999/xlink" xlink:href="//outside.example/a.svg#b"/>',
    '<text>a&nbsp;b</text><image href="https://outside.example/a.png"/>',
    '<rect style="mask:url&lpar;https://outside.example/a.png)"/>',
    '<g><image xlink:href="https://outside.example/a.png">',
    '<foreignObject><br><img src="https://outside.example/a.png"></foreignObject>',
    "<style>rect{mask:&#117;rl(https://outside.example/a.png)}</style><br>",
  ])("does not show a finished drawing that holds %s", async (part) => {
    render.mockResolvedValue({ svg: `<svg>${part}</svg>` });
    expect(await renderMermaid(`flowchart TD\nA["${part.length}"]`)).toEqual({ ok: false, error: uiText("mermaidLoadsFromWeb") });
  });

  it("shows one that only refers to its own parts, or links to a page", async () => {
    const svg = '<svg><path marker-end="url(#arrow)" style="fill:url(\'#shade\')"/><use href="#a"/><a href="https://example.com"><text>x</text></a></svg>';
    render.mockResolvedValue({ svg });
    expect(await renderMermaid("flowchart TD\nOwnA-->OwnB")).toEqual({ ok: true, svg });
  });

  it("says what xlink is in a drawing with links, which shows nothing otherwise", async () => {
    render.mockResolvedValue({ svg: '<svg id="x"><a xlink:href="https://example.com"><text>x</text></a></svg>' });
    const result = await renderMermaid("flowchart TD\nLinkA-->LinkB\nclick LinkA href \"https://example.com\"");
    if (!result.ok) throw new Error(result.error);
    expect(new DOMParser().parseFromString(result.svg, "image/svg+xml").querySelector("a")?.textContent).toBe("x");
  });

  it("shows a drawing that Mermaid wrote in HTML's spelling", async () => {
    const label = '<foreignObject><div xmlns="http://www.w3.org/1999/xhtml"><b>Go</b><br>a:&nbsp;1 &lt;b&gt;</div></foreignObject>';
    render.mockResolvedValue({ svg: `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><path marker-end="url(#a)"/>${label}</svg>` });
    const result = await renderMermaid("eventmodeling\ntf 01 evt Start { a: 1 }");
    if (!result.ok) throw new Error(result.error);
    const drawing = new DOMParser().parseFromString(result.svg, "image/svg+xml").documentElement;
    expect(drawing.textContent).toBe("Goa:\u00a01 <b>");
    expect([drawing.getAttribute("viewBox"), drawing.querySelector("foreignObject br")?.namespaceURI]).toEqual(["0 0 10 10", "http://www.w3.org/1999/xhtml"]);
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
