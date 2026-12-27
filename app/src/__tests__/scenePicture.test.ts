// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createScene, type Scene } from "../chat/drawing/scene";
import { fakeCanvas, paintedPart, type Pixel, pixelAt } from "./helpers/fakeCanvas";
import { fakeBrowser } from "./helpers/fakeScene";

/** What a person sees, looked up in the picture that is drawn without WebGL. */

let browser: ReturnType<typeof fakeBrowser>;
let frames: ((time: number) => void)[];
let time: number;
const scenes: Scene[] = [];

beforeEach(() => {
  vi.useFakeTimers();
  browser = fakeBrowser();
  fakeCanvas();
  frames = [];
  time = 0;
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(150);
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(75);
});
afterEach(() => {
  for (const scene of scenes.splice(0)) scene.end();
  vi.restoreAllMocks();
  vi.useRealTimers();
  document.body.replaceChildren();
});

const run = (count = 2) => {
  for (let i = 0; i < count; i += 1) {
    time += 16;
    for (const draw of frames.splice(0)) draw(time);
  }
};
const show = (inside: string, attributes: Record<string, string> = {}) => {
  const host = document.createElement("div");
  document.body.append(host);
  // However busy the computer is, no picture gets coarser.
  const scene = createScene({ host, isStill: true, requestFrame: (draw) => void frames.push(draw), patience: Infinity });
  scenes.push(scene);
  const element = document.createElement("a-scene");
  for (const [name, value] of Object.entries(attributes)) element.setAttribute(name, value);
  const read = (text: string) => {
    element.innerHTML = text;
    scene.read(element, false);
    run();
  };
  read(inside);
  const room = host.querySelector("div") as HTMLElement;
  return { scene, room, read, canvas: () => host.querySelector("canvas") as HTMLCanvasElement };
};

const isRed = ([red, green, blue, alpha]: Pixel) => alpha > 0 && red > 1.2 * green && red > 1.2 * blue;
const isGreen = ([red, green, blue, alpha]: Pixel) => alpha > 0 && green > 1.2 * red && green > 1.2 * blue;
const [RED, GREEN, GLASS] = ["rgb(230, 30, 30)", "rgb(30, 200, 30)", "rgb(120, 140, 220)"];

describe("the picture of a scene", () => {
  it("has a box in its middle and nothing in its corners", () => {
    const { canvas } = show(`<a-box color="${RED}"></a-box>`);
    expect(pixelAt(canvas(), 0.5, 0.5)).toSatisfy(isRed);
    expect(pixelAt(canvas(), 0.02, 0.02)[3]).toBe(0);
    expect(paintedPart(canvas()).share).toBeGreaterThan(0.1);
  });

  it("shows the nearer of two", () => {
    const boxes = [`<a-box color="${RED}" position="0 0 3"></a-box>`, `<a-box color="${GREEN}" position="0 0 -3" scale="0.5 0.5 0.5"></a-box>`];
    for (const inside of [boxes, boxes.reverse()]) {
      const { canvas } = show(inside.join(""));
      expect(paintedPart(canvas(), isRed).share).toBeGreaterThan(paintedPart(canvas(), isGreen).share * 3);
    }
  });

  it("draws a higher bar for a higher number", () => {
    const { canvas } = show(`<a-bars colors="${GREEN}" width="4" height="4" depth="1">1 9</a-bars>`);
    const { left, right } = paintedPart(canvas());
    const middle = (left + right) / 2;
    const heightIn = (from: number, to: number) => {
      const rows = Array.from({ length: 75 }, (_, row) => row).filter((row) => Array.from({ length: 40 }, (_, step) => from + ((to - from) * step) / 40).some((across) => pixelAt(canvas(), across, row / 75)[3] > 0));
      return rows.length;
    };
    expect(heightIn(middle, right)).toBeGreaterThan(1.6 * heightIn(left, middle));
  });

  it("lets a surface rise", () => {
    const high = show("<a-surface>0 0 0\n0 9 0\n0 0 0\n</a-surface>").canvas();
    const flat = show(`<a-surface min="0" max="9">0 0 0\n0 0 0\n0 0 0\n</a-surface>`).canvas();
    const steepness = (canvas: HTMLCanvasElement) => {
      const { top, bottom, left, right } = paintedPart(canvas);
      return (bottom - top) / (right - left);
    };
    expect(steepness(high)).toBeGreaterThan(1.3 * steepness(flat));
  });
});

describe("a lamp", () => {
  const middleWith = (inside: string) => pixelAt(show(`<a-box color="rgb(150, 150, 150)"></a-box>${inside}`).canvas(), 0.5, 0.5);
  const lamp = (color: string) => `<a-light type="point" color="${color}" intensity="2" position="1 1 2"></a-light><a-light type="ambient" intensity="0.1"></a-light>`;

  it("gives its light and its colour, and the rest is darker", () => {
    expect(middleWith("").slice(0, 3)).toEqual(Array(3).fill(middleWith("")[0]));
    expect(middleWith(lamp(RED))).toSatisfy(isRed);
    expect(middleWith(lamp(GREEN))).toSatisfy(isGreen);
    expect(middleWith(lamp(RED).replace("1 1 2", "-1 0 -9"))[0]).toBeLessThan(middleWith("")[0]);
  });
});

describe("each kind of shape", () => {
  it.each([
    "<a-box></a-box>",
    "<a-sphere></a-sphere>",
    `<a-sphere theta-length="90"></a-sphere>`,
    "<a-cylinder></a-cylinder>",
    "<a-cone></a-cone>",
    "<a-torus></a-torus>",
    "<a-ring></a-ring>",
    "<a-circle></a-circle>",
    "<a-gear></a-gear>",
    `<a-plane position="0 1 0"></a-plane>`,
    `<a-line start="0 0 0" end="2 2 0" width="0.3"></a-line>`,
    `<a-tube path="0 0 0, 1 1 0, 2 0 0" radius="0.2"></a-tube>`,
    `<a-spring height="2" radius="0.5" width="0.2"></a-spring>`,
    "<a-surface>1 2\n3 4\n</a-surface>",
    "<a-bars>1 2\n3 4\n</a-bars>",
  ])("is drawn, in its colour: %s", (inside) => {
    const { canvas } = show(inside.replace(" ", ` color="${RED}" `).replace(/^<(a-\w+)>/, `<$1 color="${RED}">`));
    expect(paintedPart(canvas(), isRed).share).toBeGreaterThan(0.02);
    expect(paintedPart(canvas(), isRed).share).toBeCloseTo(paintedPart(canvas()).share, 2);
  });
});

describe("where a shape is", () => {
  const boundsOf = (inside: string) => paintedPart(show(`${inside}<a-box position="0 0 0" color="${GREEN}"></a-box>`).canvas(), isRed);

  it("follows its position, its turn, its scale and its group", () => {
    const box = (attributes: string) => boundsOf(`<a-box color="${RED}" ${attributes}></a-box>`);
    const plain = box(`position="3 0 0"`);
    const high = box(`position="3 3 0"`);
    expect(high.bottom).toBeLessThan(plain.bottom);
    const steepness = ({ top, bottom, left, right }: typeof plain) => (bottom - top) / (right - left);
    expect(steepness(box(`position="3 0 0" scale="1 4 1"`))).toBeGreaterThan(2 * steepness(plain));
    const long = box(`position="0 3 0" width="6"`);
    const upright = box(`position="0 3 0" width="6" rotation="0 0 90"`);
    expect(upright.bottom - upright.top).toBeGreaterThan(1.5 * (long.bottom - long.top));
    const inGroup = boundsOf(`<a-entity position="3 3 0"><a-box color="${RED}"></a-box></a-entity>`);
    expect(inGroup).toEqual(high);
  });

  it("is nowhere when it is hidden, and lets through what is behind it when it is clear", () => {
    expect(boundsOf(`<a-box color="${RED}" position="3 0 0" visible="false"></a-box>`).share).toBe(0);
    const { canvas } = show(`<a-box color="${RED}" opacity="0.5"></a-box>`);
    expect(pixelAt(canvas(), 0.5, 0.5)[3]).toBeLessThan(140);
  });
});

describe("the sky", () => {
  it("stands behind the picture, and is gone when the scene has none", () => {
    const { room, read } = show(`<a-sky color="rgb(10, 20, 90)"></a-sky><a-box></a-box>`);
    expect(room.style.background).toBe("rgb(10, 20, 90)");
    read("<a-box></a-box>");
    expect(room.style.background).toBe("");
  });
});

describe("the names of a field of bars", () => {
  it("stand along its sides", () => {
    // Names that would touch are left out, so this picture is a wide one.
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(600);
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(300);
    const { room } = show(`<a-bars rows="North,South" cols="Spring,Autumn">1 2\n3 4\n</a-bars>`);
    const names = [...room.querySelectorAll("span")].filter(({ style }) => Number(style.opacity) > 0.5).map(({ textContent }) => textContent);
    expect(names.sort()).toEqual(["Autumn", "North", "South", "Spring"]);
  });

  it("go with it when a box takes its place", () => {
    const { room, read } = show(`<a-bars rows="North,South">1 2\n3 4\n</a-bars>`);
    read("<a-box></a-box>");
    expect(room.querySelectorAll("span")).toHaveLength(0);
  });
});

describe("something clear", () => {
  const ball = `<a-sphere radius="0.7" color="${RED}" opacity="0.8" position="0 2 0"></a-sphere>`;
  const inFront = ball.replace("0 2 0", "0 2 1.1");
  const shell = `<a-sphere radius="2" color="${GLASS}" opacity="0.3" position="0 2 0"></a-sphere>`;
  const plate = `<a-box width="9" height="5" depth="0.1" color="${GLASS}" opacity="0.3" position="2 2 3"></a-box>`;
  const besides = `<a-sphere radius="2" color="${GLASS}" opacity="0.3" position="3 2 1"></a-sphere>`;

  it.each([
    ["in the middle of a shell", ball + shell],
    ["in a shell that comes first", shell + ball],
    ["in the front half of a shell", inFront + shell],
    ["in the front half of a shell that comes first", shell + inFront],
    ["in one of two shells", shell + ball + besides],
    ["behind a plate", plate + ball],
    ["in a mirrored shell", shell.replace("<a-sphere", `<a-sphere scale="-1 1 1"`) + ball],
    ["in a tank", `<a-box width="4" height="4" depth="4" color="${GLASS}" opacity="0.3" position="0 2 0"></a-box>${ball}`],
  ])("does not hide what is %s", (_, inside) => {
    const alone = paintedPart(show(inside.replaceAll('opacity="0.3"', 'opacity="0"')).canvas(), isRed).share;
    expect(paintedPart(show(inside).canvas(), isRed).share).toBeGreaterThan(alone * 0.9);
  });

  it("is one even layer from every side", () => {
    const { canvas, scene, room } = show(`<a-box color="${GLASS}" opacity="0.5"></a-box>`);
    scene.listen();
    browser.see(true);
    for (let i = 0; i < 6; i += 1) {
      room.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft" }));
      run(30);
      expect(paintedPart(canvas(), ([, , , alpha]) => alpha > 135).share).toBe(0);
    }
  });
});

describe("a hand on the picture", () => {
  const start = () => {
    const shown = show(`<a-box color="${RED}"></a-box><a-box color="${GREEN}" position="1 0 0"></a-box>`);
    shown.scene.listen();
    browser.see(true);
    shown.room.setPointerCapture = () => {};
    const look = () => {
      run(60);
      const [red, green, all] = [isRed, isGreen, undefined].map((matches) => paintedPart(shown.canvas(), matches));
      return { red: red.share, green: green.share, all: all.share, height: all.bottom - all.top };
    };
    return { ...shown, look };
  };
  const press = (room: HTMLElement, key: string, count = 3) => {
    for (let i = 0; i < count; i += 1) room.dispatchEvent(new KeyboardEvent("keydown", { key, cancelable: true }));
  };

  it("turns it to the left and to the right with the keys", () => {
    const [left, right] = ["ArrowLeft", "ArrowRight"].map((key) => {
      const { room, look } = start();
      const before = look();
      press(room, key);
      const after = look();
      return after.green - after.red - (before.green - before.red);
    });
    expect(left * right).toBeLessThan(0);
    expect(Math.min(Math.abs(left), Math.abs(right))).toBeGreaterThan(0.01);
  });

  it("looks from higher and from lower with the keys", () => {
    const heights = ["ArrowUp", "ArrowDown"].map((key) => {
      const { scene, room, look } = start();
      const { pitch } = scene.state();
      press(room, key);
      look();
      return scene.state().pitch - pitch;
    });
    expect(heights[0]).toBeGreaterThan(0.1);
    expect(heights[1]).toBeLessThan(-0.1);
  });

  const pointer = (type: string, pointerId: number, clientX: number, clientY: number) =>
    Object.assign(new MouseEvent(type, { bubbles: true, button: 0, buttons: 1, clientX, clientY }), { pointerId, pointerType: "touch" });
  it.each([
    ["the plus key", (room: HTMLElement) => press(room, "+"), 1],
    ["the minus key", (room: HTMLElement) => press(room, "-"), -1],
    ["the wheel", (room: HTMLElement) => room.dispatchEvent(new WheelEvent("wheel", { deltaY: -30, ctrlKey: true })), 1],
    [
      "two fingers",
      (room: HTMLElement) => {
        for (const event of [pointer("pointerdown", 1, 60, 30), pointer("pointerdown", 2, 80, 30), pointer("pointermove", 2, 81, 30), pointer("pointermove", 2, 90, 30)]) room.dispatchEvent(event);
      },
      1,
    ],
  ])("makes it larger or smaller with %s", (_, zoom, way) => {
    const { room, look } = start();
    const before = look().all;
    zoom(room);
    const ratio = look().all / before;
    expect(way > 0 ? ratio : 1 / ratio).toBeGreaterThan(1.15);
  });

  it("tilts and turns it with one finger", () => {
    const { scene, room } = start();
    const { yaw, pitch } = scene.state();
    room.dispatchEvent(pointer("pointerdown", 1, 60, 30));
    room.dispatchEvent(pointer("pointermove", 1, 90, 60));
    expect(scene.state().yaw).toBeLessThan(yaw - 0.1);
    expect(scene.state().pitch).toBeGreaterThan(pitch + 0.1);
  });
});
