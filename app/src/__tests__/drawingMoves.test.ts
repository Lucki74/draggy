// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createMoves, type Moves } from "../chat/drawing/moves";
import { fakeMotion, type Movement } from "./helpers/fakeMotion";

let movements: Movement[];
let moves: Moves;

const show = (html: string) => {
  document.body.innerHTML = html;
  return document.body.firstElementChild!;
};
const namesOfMoved = () => movements.map(({ element }) => element.localName);
const firstFrameOf = (selector: string) => movements.find(({ element }) => element === document.querySelector(selector))?.frames[0];

beforeEach(() => {
  movements = fakeMotion();
  moves = createMoves(window);
});
afterEach(() => vi.restoreAllMocks());

describe("how a part arrives", () => {
  it("brings a short line word by word, and gives the text back afterwards", () => {
    const line = show("<p>Coffee is <b>still</b> there</p>");
    const text = line.firstChild;
    moves.arrive(line);
    expect([...line.querySelectorAll("draggy-word")].map((word) => word.textContent)).toEqual(["Coffee", "is", "still", "there"]);
    expect(movements[1].delay).toBeGreaterThan(movements[0].delay);
    moves.finish();
    expect(line.innerHTML).toBe("Coffee is <b>still</b> there");
    expect(line.firstChild).toBe(text);
  });

  it("never takes a text apart that a script may still change", () => {
    const line = show("<p>Coffee is there</p>");
    moves.arrive(line, 0, { mayChange: false });
    expect(line.childNodes).toHaveLength(1);
    expect(movements.map(({ element }) => element)).toEqual([line]);
  });

  it("raises a long line as one", () => {
    const line = show(`<p>${"word ".repeat(15)}</p>`);
    moves.arrive(line);
    expect(movements.map(({ element }) => element)).toEqual([line]);
  });

  it("brings rows one after another, and the last of many not late", () => {
    moves.arrive(show(`<ul>${"<li>one</li>".repeat(200)}</ul>`));
    const delays = movements.map(({ delay }) => delay);
    expect(delays).toHaveLength(200);
    expect(delays).toEqual([...delays].sort((a, b) => a - b));
    expect(Math.max(...delays)).toBeLessThan(400);
  });

  it("grows a bar along the side that says its length", () => {
    moves.arrive(show(`<div><i class="wide" style="width:40%;background-color:red"></i><div style="align-items:end"><i class="tall" style="height:40%;background-color:red"></i></div></div>`));
    expect(firstFrameOf(".wide")).toMatchObject({ transform: "scaleX(0)" });
    expect(firstFrameOf(".tall")).toMatchObject({ transform: "scaleY(0)", transformOrigin: "50% 100%" });
  });

  it("fades an empty container in only when it shows by itself", () => {
    const PLAIN = "background-image:none;box-shadow:none;border-width:0";
    moves.open(show(`<div style="${PLAIN}"></div>`));
    expect(movements).toEqual([]);
    moves.open(show(`<div style="${PLAIN};background-color:red"></div>`));
    expect(movements).toHaveLength(1);
  });
});

describe("a drawing", () => {
  const CHART = `<svg width="300" height="100">
    <rect class="card" x="0" y="0" width="300" height="100"/>
    <rect class="one" x="10" y="40" width="20" height="50"/>
    <rect class="two" x="50" y="60" width="20" height="30"/>
    <path class="line" style="fill:none;stroke:red" d="M0 0L9 9"/><circle style="fill:red" class="point" r="3"/><text>May</text></svg>`;

  it("grows bars from the line they share, draws lines and pops points", () => {
    moves.drawShapes(show(CHART), () => 0);
    expect(firstFrameOf(".one")).toEqual({ transform: "translate(0px,90px) scaleY(0) translate(0px,-90px)" });
    expect(firstFrameOf(".two")).toEqual({ transform: "translate(0px,90px) scaleY(0) translate(0px,-90px)" });
    expect(firstFrameOf(".card")).toEqual({ opacity: 0 });
    expect(firstFrameOf(".line")).toMatchObject({ strokeDashoffset: "100px" });
    expect(firstFrameOf(".point")).toMatchObject({ transform: expect.stringContaining("scale(0)") });
    expect(firstFrameOf("text")).toEqual({ opacity: 0 });
  });

  it("leaves out what is only defined, and stops at a sane number of shapes", () => {
    moves.drawShapes(show(`<svg><defs><rect width="5" height="5"/></defs>${"<circle r='1'/>".repeat(900)}</svg>`), () => 0);
    expect(namesOfMoved()).not.toContain("rect");
    expect(movements.length).toBeLessThanOrEqual(400);
  });

  it("fills a ring once round: each arc waits for the one before", () => {
    const arc = `<circle pathLength="100" style="fill:none;stroke-dasharray:50 100"/>`;
    moves.drawShapes(show(`<svg>${arc}${arc}</svg>`), () => 0);
    const runs = movements.filter(({ frames }) => "strokeDasharray" in frames[0]);
    expect(runs).toHaveLength(2);
    expect(runs[1].delay - runs[0].delay).toBeGreaterThan(300);
  });
});
