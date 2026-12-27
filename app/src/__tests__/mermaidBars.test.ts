// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import mermaid from "mermaid";
import { withBarsFromZero } from "../chat/mermaid";

/** The scale the real library ends up with for a chart as Draggy hands it over. */
async function scaleOf(source: string) {
  // The app parses a diagram first as well, which is when the library loads its kinds.
  await mermaid.parse(source);
  const diagram = await mermaid.mermaidAPI.getDiagramFromText(await withBarsFromZero(mermaid, source));
  const { yAxis } = (diagram.db as unknown as { getXYChartData: () => { yAxis: { title: string; min: number; max: number } } }).getXYChartData();
  return { title: yAxis.title, min: yAxis.min, max: yAxis.max };
}

const chart = (...lines: string[]) => ["xychart-beta", "  x-axis [Jan, Feb, Mar]", ...lines.map((line) => `  ${line}`)].join("\n");

describe("the scale of a bar chart", () => {
  it("starts at zero when the chart names no range, and keeps the axis title", async () => {
    expect(await scaleOf(chart("bar [10, 14, 21]"))).toEqual({ title: "", min: 0, max: 21 });
    expect(await scaleOf(chart('y-axis "Visits"', "bar [10, 14, 21]", "line [12, 9, 30]"))).toEqual({ title: "Visits", min: 0, max: 30 });
  });

  it("keeps the range the chart names", async () => {
    expect(await scaleOf(chart('y-axis "Visits" 5 --> 40', "bar [10, 14, 21]"))).toEqual({ title: "Visits", min: 5, max: 40 });
  });

  it("leaves charts with values below zero, and charts of lines only, to the library", async () => {
    expect(await scaleOf(chart("bar [-5, 14, 21]"))).toMatchObject({ min: -5, max: 21 });
    expect(await scaleOf(chart("line [10, 14, 21]"))).toMatchObject({ min: 10, max: 21 });
  });

  it("touches no other kind of diagram", async () => {
    const source = "pie\n  \"Cats\" : 10";
    expect(await withBarsFromZero(mermaid, source)).toBe(source);
  });
});
