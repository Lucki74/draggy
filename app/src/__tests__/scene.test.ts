// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createScene, type Scene, type SceneOptions } from "../chat/drawing/scene";
import { startPage } from "../chat/drawing/scenePageScript";
import { fakeBrowser, parseScene } from "./helpers/fakeScene";

const send = (name: string, value: unknown) => {
  if (!sent.has(name)) sent.set(name, []);
  sent.get(name)?.push(value);
};
/** Answers every call, so that a scene draws as if there were a graphics card. */
function fakeContext(canvas: HTMLCanvasElement) {
  const loseContext = () => canvas.dispatchEvent(new Event("webglcontextlost", { cancelable: true }));
  const drawElements = () => {
    drawn.push(isHiding);
    vi.advanceTimersByTime(slowness);
  };
  const answers = { canvas, drawingBufferWidth: 600, drawingBufferHeight: 300, getExtension: () => ({ loseContext }), getProgramParameter: () => canLink, drawElements, depthMask: (isOn: boolean) => void (isHiding = isOn), drawArrays: () => void (nets += 1), getUniformLocation: (_: unknown, name: string) => name, uniform1f: send, uniform1i: send, uniform3fv: send, uniform4fv: send };
  return new Proxy(answers, { get: (known, name) => known[name as keyof typeof known] ?? (() => ({})) });
}

let browser: ReturnType<typeof fakeBrowser>;
let frames: ((time: number) => void)[];
let opened: HTMLCanvasElement[];
let time: number;
let canLink: boolean;
/** One for each thing that was drawn: whether it hides what is drawn after it. */
let drawn: boolean[];
let isHiding: boolean;
/** How many milliseconds each shape takes. */
let slowness: number;
/** How many flat squares were drawn, which here are only nets on the floor. */
let nets: number;
/** What the card was told since the last `sent.clear()`, by the name it has in the shaders. */
const sent = new Map<string, unknown[]>();
const scenes: Scene[] = [];

const run = (count = 1) => {
  for (let i = 0; i < count; i += 1) {
    time += 16;
    for (const draw of frames.splice(0)) draw(time);
  }
};
const start = (inside: string, options: Partial<SceneOptions> = {}) => {
  const host = document.createElement("div");
  document.body.replaceChildren(host);
  const scene = createScene({ host, isStill: false, requestFrame: (draw) => void frames.push(draw), ...options });
  scenes.push(scene);
  const element = document.createElement("a-scene");
  element.innerHTML = inside;
  scene.read(element, false);
  return { host, scene, element, room: host.querySelector("div") as HTMLElement };
};
const namesSeen = (host: Element) => [...host.querySelectorAll("span")].filter(({ style }) => Number(style.opacity) > 0).map(({ textContent }) => textContent);
const pointer = (type: string, values: PointerEventInit) => Object.assign(new MouseEvent(type, { bubbles: true, ...values }), { pointerId: values.pointerId ?? 1, pointerType: "mouse" });
const canvasesIn = (host: Element) => host.querySelectorAll("canvas").length;
const loseContext = (host: Element) => host.querySelector("canvas")?.dispatchEvent(new Event("webglcontextlost", { cancelable: true }));

beforeEach(() => {
  vi.useFakeTimers();
  browser = fakeBrowser();
  frames = [];
  opened = [];
  time = 0;
  canLink = true;
  drawn = [];
  isHiding = true;
  slowness = 0;
  nets = 0;
  sent.clear();
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(600);
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(300);
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (this: HTMLCanvasElement, kind: string) {
    if (kind !== "webgl2") return null;
    opened.push(this);
    return fakeContext(this) as unknown as WebGL2RenderingContext;
  } as HTMLCanvasElement["getContext"]);
});
afterEach(() => {
  for (const scene of scenes.splice(0)) scene.end();
  vi.restoreAllMocks();
  vi.useRealTimers();
  document.body.replaceChildren();
});

describe("what the graphics card is told", () => {
  /** The parts of one picture of a scene at rest. */
  const picture = (inside: string) => {
    const { scene } = start(inside);
    scene.stand();
    run(60);
    scene.repaint();
    drawn = [];
    nets = 0;
    sent.clear();
    run(1);
    return { shapes: drawn.length, squares: nets, passes: new Set(sent.get("pass")) };
  };

  it("draws each shape twice, once for its shadow, and the floor", () => {
    expect(picture("<a-box></a-box><a-sphere></a-sphere>")).toMatchObject({ shapes: 4, squares: 1 });
  });

  it.each([
    ["a halo round what glows, which has no shadow", `<a-sphere emissive="gold"></a-sphere>`, { shapes: 1, squares: 2 }],
    ["the way round of what goes round something", `<a-entity animation="to: 0 360 0; loop: true"><a-sphere radius="0.1" position="3 0 0"></a-sphere></a-entity>`, { shapes: 2, squares: 2 }],
    ["nothing for what is hidden", `<a-box></a-box><a-box visible="false"></a-box>`, { shapes: 2 }],
  ])("draws %s", (_, inside, parts) => {
    expect(picture(inside)).toMatchObject(parts);
  });

  it("has the lamps, each at its place, and less light from the sky with them", () => {
    picture("<a-box></a-box>");
    expect(sent.get("lampCount")).toEqual([0]);
    expect(sent.get("daylight")).toEqual([1]);
    picture(`<a-box></a-box><a-light type="point" position="1 2 3" intensity="0.5"></a-light>`);
    const [[x, y, z, power]] = sent.get("lamps[0]") as number[][];
    expect([x, y, z]).toEqual([1, 2, 3]);
    expect(power).toBeGreaterThan(0.3);
    expect(sent.get("daylight")).toEqual([expect.closeTo(0.12)]);
  });

  it("grows dark slowly when a lamp is written, but starts dark where one is there already", () => {
    const lamp = `<a-light type="point" position="1 2 3"></a-light>`;
    const { scene, element } = start("<a-box></a-box>");
    run(30);
    element.innerHTML += lamp;
    scene.read(element, true);
    run(1);
    expect(sent.get("daylight")?.at(-1)).toBeGreaterThan(0.8);
    run(60);
    expect(sent.get("daylight")?.at(-1)).toBeCloseTo(0.12);
    scene.end();
    sent.clear();
    start(`<a-box></a-box>${lamp}`);
    run(1);
    expect(sent.get("daylight")).toEqual([expect.closeTo(0.12)]);
  });

  it.each([`position="-3 4 0"`, `x="-3" y="4" z="0"`])("has the sun where a light says: %s", (place) => {
    picture("<a-box></a-box>");
    const [usual] = sent.get("sun") as number[][];
    picture(`<a-box></a-box><a-light type="directional" ${place}></a-light>`);
    expect(sent.get("sun")).toEqual([[expect.closeTo(-0.6), expect.closeTo(0.8), 0]]);
    expect(usual[0]).toBeGreaterThan(0);
  });

  it("is lit once the text is complete", () => {
    const { scene } = start("<a-box></a-box>");
    run(30);
    expect(sent.get("lit")?.at(-1)).toBe(0);
    scene.begin();
    run(120);
    expect(sent.get("lit")?.at(-1)).toBe(1);
  });
});

describe("a scene", () => {
  it("comes to rest and asks for no more pictures", () => {
    const { scene } = start("<a-box></a-box>");
    scene.begin();
    run(400);
    expect(frames).toHaveLength(0);
    scene.repaint();
    expect(frames).toHaveLength(1);
  });

  it("spends nothing on a shape that is fully clear", () => {
    const { scene } = start(`<a-box opacity="0"></a-box><a-box opacity="0.5"></a-box>`);
    scene.stand();
    run(1);
    expect(drawn).toHaveLength(1);
  });

  it("does without WebGL when it is so slow that only the processor can be drawing", () => {
    const shapesDrawn = (count: number, milliseconds: number, pause: number, patience?: number) => {
      slowness = milliseconds;
      drawn = [];
      const { scene } = start(`<a-box opacity="0.5"></a-box>`.repeat(count - 1) + `<a-box opacity="0.5" animation="property: rotation; to: 0 360 0; loop: true"></a-box>`, { patience });
      scene.stand();
      run(1);
      const first = drawn.length;
      time += pause;
      run(1);
      drawn = [];
      run(1);
      scene.end();
      return { first, later: drawn.length };
    };
    expect(shapesDrawn(200, 0, 0)).toEqual({ first: 200, later: 200 });
    // A first picture that is too much ends early. One of few shapes is looked at only when there was a long wait.
    expect(shapesDrawn(200, 5, 0)).toEqual({ first: 151, later: 0 });
    expect(shapesDrawn(20, 50, 0)).toEqual({ first: 20, later: 20 });
    expect(shapesDrawn(20, 50, 1000)).toEqual({ first: 20, later: 0 });
    expect(shapesDrawn(20, 1, 1000)).toEqual({ first: 20, later: 20 });
    expect(shapesDrawn(200, 5, 1000, Infinity)).toEqual({ first: 200, later: 200 });
  });

  it("looks at the time again when many more shapes have come", () => {
    const { scene, element } = start(`<a-box opacity="0.5"></a-box>`);
    run(100);
    slowness = 5;
    element.innerHTML = `<a-box opacity="0.5"></a-box>`.repeat(300);
    scene.read(element, false);
    scene.stand();
    run(1);
    drawn = [];
    scene.repaint();
    run(1);
    expect(drawn).toHaveLength(0);
  });

  it("lets nothing clear hide something else that is clear", () => {
    const { scene } = start(`<a-sphere opacity="0.3"></a-sphere><a-sphere radius="0.5" opacity="0.8"></a-sphere><a-box position="3 0 0"></a-box>`);
    scene.stand();
    run(1);
    expect(drawn.slice(-3)).toEqual([true, false, false]);
  });

  describe("whose own text is whole while the page goes on", () => {
    const turning = `<a-box label="A"></a-box><a-box position="2 0 0" animation="property: rotation; to: 0 360 0; loop: true"></a-box>`;
    /** The turn of the camera from one picture to the next. */
    const stepsOf = (scene: Scene, count: number) =>
      Array.from({ length: count }, () => {
        const { yaw } = scene.state();
        run(1);
        return scene.state().yaw - yaw;
      });
    const jerkOf = (steps: number[]) => Math.max(...steps.slice(1).map((step, index) => Math.abs(step - steps[index])));
    const rest = () => {
      const parts = start("<a-box></a-box>");
      parts.element.innerHTML = turning;
      parts.scene.read(parts.element, true);
      const drifting = stepsOf(parts.scene, 120);
      parts.scene.read(parts.element, false);
      return { ...parts, drifting };
    };

    it.each([2, 10, 40])("comes to rest softly, and turns to its end softly %s seconds later", (seconds) => {
      const { scene, drifting } = rest();
      const fading = stepsOf(scene, 200);
      expect(drifting.at(-1)).toBeGreaterThan(0.001);
      expect(jerkOf([...drifting.slice(-3), ...fading])).toBeLessThan(0.0001);
      expect(frames).toHaveLength(0);
      expect(scene.waiting()).toBe(0);
      time += seconds * 1000;
      scene.begin();
      const turn = stepsOf(scene, 200);
      expect(turn[0]).toBeCloseTo(0, 4);
      expect(jerkOf(turn)).toBeLessThan(0.001);
      expect(scene.state().yaw).toBeCloseTo(-0.5);
    });

    it("draws again for new looks and more tags, and then rests again", () => {
      const { scene, element } = rest();
      run(200);
      scene.repaint();
      expect(frames).toHaveLength(1);
      run(2);
      expect(frames).toHaveLength(0);
      element.innerHTML += "<a-sphere></a-sphere>";
      scene.read(element, true);
      expect(stepsOf(scene, 200).at(-1)).toBeGreaterThan(0.001);
      scene.read(element, false);
      run(300);
      expect(frames).toHaveLength(0);
      expect(scene.state().keys).toHaveLength(3);
    });

    it("answers a hand and a new size, and then rests again", () => {
      const { scene, room } = rest();
      run(200);
      room.setPointerCapture = () => {};
      scene.listen();
      browser.see(true);
      run(5);
      expect(frames).toHaveLength(0);
      browser.resize();
      expect(frames).toHaveLength(1);
      run(5);
      expect(frames).toHaveLength(0);
      const { yaw } = scene.state();
      for (const [kind, x, buttons] of [["pointerdown", 100, 1], ["pointermove", 110, 1], ["pointermove", 180, 1], ["pointerup", 180, 0]] as const) {
        room.dispatchEvent(pointer(kind, { button: 0, buttons, clientX: x, clientY: 100 }));
        run(1);
      }
      run(300);
      expect(Math.abs(scene.state().yaw - yaw)).toBeGreaterThan(0.1);
      expect(frames).toHaveLength(0);
    });

    it("is taken over at rest without a jump, and moves by itself at full speed in the end", () => {
      const { scene, host } = rest();
      run(200);
      scene.hold();
      const state = JSON.parse(JSON.stringify(scene.state()));
      const { scene: next, host: nextHost } = start(turning, { state });
      next.takeOver(state);
      expect(next.state()).toMatchObject({ yaw: state.yaw, pitch: state.pitch, fit: state.fit });
      const place = (from: Element) => from.querySelector("span")?.style.transform;
      expect(place(nextHost)).toBe(place(host));
      next.begin();
      run(400);
      expect(next.state().lit).toBe(1);
      expect(frames).toHaveLength(1);
    });
  });

  it("goes on in another copy where this one is", () => {
    const { scene } = start("<a-box></a-box>");
    run(30);
    const state = JSON.parse(JSON.stringify(scene.state()));
    scene.hold();
    run(30);
    const next = start("<a-box></a-box><a-sphere></a-sphere>", { state }).scene;
    expect(next.state()).toMatchObject({ yaw: state.yaw, radius: state.radius, fit: state.fit });
    expect(next.waiting()).toBeGreaterThan(0);
    expect(scene.state().yaw).toBe(state.yaw);
  });

  it("does not let a shape arrive twice when it hears late where the other copy was", () => {
    const named = `<a-box label="A"></a-box>`;
    const { scene } = start(named);
    run(100);
    const { host, scene: next } = start(named);
    run(1);
    next.takeOver(scene.state());
    run(1);
    expect(host.querySelector("span")?.style.opacity).toBe("0.86");
    expect(next.state().yaw).toBeCloseTo(scene.state().yaw, 1);
    expect(next.state().fit?.[0]).toBeCloseTo(scene.state().fit?.[0] ?? 0, 1);
  });

  it("waits where the other copy was until that one is gone", () => {
    const { scene } = start("<a-box></a-box>");
    run(30);
    const { scene: next } = start("<a-box></a-box>");
    next.takeOver(scene.state());
    const { yaw, lit } = next.state();
    for (let i = 0; i < 20; i += 1) {
      next.repaint();
      run(1);
    }
    expect(next.state()).toMatchObject({ yaw, lit });
    next.begin();
    run(60);
    expect(next.state().lit).toBeGreaterThan(lit);
  });

  it("has what hangs on a slider in its place from the first picture on", () => {
    document.body.innerHTML = `<input id="far" type="range" value="100">`;
    const slider = document.body.firstElementChild as Element;
    const element = document.createElement("a-scene");
    element.innerHTML = `<a-box></a-box><a-box label="A" animation="property: position; to: 9 0 0; slider: #far"></a-box>`;
    const host = document.createElement("div");
    document.body.replaceChildren(slider, host, element);
    const scene = createScene({ host, isStill: false, requestFrame: (draw) => void frames.push(draw) });
    scenes.push(scene);
    scene.read(element, false);
    const { center } = scene.state();
    scene.takeOver({ ...scene.state(), center: [4.5, 0, 0], radius: 5, lit: 1 });
    scene.begin();
    const place = () => host.querySelector("span")?.style.transform;
    const first = place();
    run(1);
    expect(center).toBeNull();
    expect(Number(place()?.match(/([\d.]+)px/)?.[1])).toBeCloseTo(Number(first?.match(/([\d.]+)px/)?.[1]), -1);
  });

  const runAt = (gap: number, count: number) => {
    for (let i = 0; i < count; i += 1) {
      time += gap - 16;
      run(1);
    }
  };
  it("stands in time however slow the pictures are", () => {
    for (const gap of [16, 150, 390]) {
      const { host, scene } = start(`<a-box label="A"></a-box>`);
      scene.begin();
      runAt(gap, Math.ceil(4500 / gap));
      expect(scene.state()).toMatchObject({ lit: 1, yaw: expect.closeTo(-0.5, 2) });
      expect(host.querySelector("span")?.style.opacity).toBe("0.86");
    }
  });

  it("stands at once when a picture takes a second, but goes on where it was after a pause", () => {
    const { scene } = start("<a-box></a-box>");
    scene.begin();
    run(10);
    const { lit } = scene.state();
    runAt(60_000, 1);
    expect(scene.state().lit - lit).toBeLessThan(0.05);
    runAt(1000, 3);
    expect(scene.state().lit).toBe(1);
    run(2);
    expect(frames).toHaveLength(0);
  });

  it("fades from one net on the floor to the next", () => {
    const { scene, element } = start("<a-box></a-box>");
    scene.stand();
    run(5);
    expect(frames).toHaveLength(0);
    nets = 0;
    element.innerHTML = `<a-box width="30"></a-box>`;
    scene.read(element, false);
    const counts = Array.from({ length: 200 }, () => {
      nets = 0;
      run(1);
      return nets;
    });
    expect(counts.filter((count) => count === 2).length).toBeGreaterThan(10);
    expect(Math.max(...counts)).toBe(2);
    expect(frames).toHaveLength(0);
  });

  it("takes the shorter way back after it has drifted round more than once", () => {
    const { scene } = start("<a-box></a-box>");
    const { yaw, ...rest } = scene.state();
    scene.takeOver({ ...rest, yaw: 4 * Math.PI + yaw });
    scene.begin();
    const turns = Array.from({ length: 250 }, () => {
      run(1);
      return scene.state().yaw;
    });
    expect(turns.at(-1)).toBeCloseTo(-0.5);
    expect(Math.max(...turns) - Math.min(...turns)).toBeLessThan(Math.PI);
  });

  it.each([
    ["a property nothing here has", `<a-box animation="property: material.metalness; to: 1; loop: true"></a-box>`],
    ["a word that means nothing", `<a-box animation="property: lit; to: 1; loop: true"></a-box>`],
    ["something to where it is", `<a-box position="1 0 0" animation="property: position.x; to: 1; loop: true"></a-box>`],
    ["a colour into itself", `<a-box color="red" animation="property: color; to: red; loop: true"></a-box>`],
    ["a group with nothing in it", `<a-box></a-box><a-entity animation="to: 0 360 0; loop: true"></a-entity>`],
    ["the opacity of a group", `<a-entity animation="property: opacity; to: 0; loop: true"><a-box></a-box></a-entity>`],
    ["the light of a box", `<a-box animation="property: intensity; to: 5; loop: true"></a-box>`],
    ["a light without a place", `<a-box></a-box><a-light type="ambient" animation="property: position; to: 5 0 0; loop: true"></a-light>`],
    ["something hidden", `<a-box></a-box><a-entity visible="false"><a-box animation="to: 0 360 0; loop: true"></a-box></a-entity>`],
  ])("comes to rest although an animation without end turns %s", (_, inside) => {
    const { scene } = start(inside);
    scene.begin();
    run(400);
    expect(frames).toHaveLength(0);
  });

  it.each([
    ["a group with something in it", `<a-entity animation="to: 0 360 0; loop: true"><a-box></a-box></a-entity>`],
    ["an empty group that a line ends at", `<a-line start="0 0 0" end="#a"></a-line><a-entity id="a" position="1 0 0" animation="property: position; to: 2 0 0; loop: true"></a-entity>`],
    ["a lamp that goes on and off", `<a-box></a-box><a-light type="point" animation="property: intensity; to: 0; loop: true"></a-light>`],
    ["a box back from where another motion led it", `<a-box animation="property: position; to: 3 0 0; dur: 100" animation__back="property: position; to: 0 0 0; loop: true"></a-box>`],
  ])("goes on moving %s", (_, inside) => {
    const { scene } = start(inside);
    scene.begin();
    run(400);
    expect(frames).toHaveLength(1);
  });

  it("is not drawn again for what is written elsewhere, but for its own slider", () => {
    const { scene, host, element } = start("");
    host.insertAdjacentHTML("afterend", `<textarea></textarea><input id="far" type="range" value="0"><button></button>`);
    const [text, slider] = ["textarea", "input"].map((name) => document.querySelector(name) as HTMLInputElement);
    element.innerHTML = `<a-box animation="property: position; to: 9 0 0; slider: #far"></a-box>`;
    host.after(element);
    scene.read(element, false);
    scene.listen();
    browser.see(true);
    scene.stand();
    run(300);
    const type = (input: HTMLInputElement, value: string) => {
      input.value = value;
      input.dispatchEvent(new Event("input", { bubbles: true }));
    };
    for (const letter of "hello") type(text, letter);
    expect(frames).toHaveLength(0);
    type(slider, "50");
    expect(frames).toHaveLength(1);
    run(300);
    expect(frames).toHaveLength(0);
    // A script of the page may move the slider when something else is used.
    slider.value = "80";
    type(text, "80");
    expect(frames).toHaveLength(1);
  });

  it("gives its context back when it is drawn out of view", () => {
    for (const isToldFirst of [true, false]) {
      const { host, scene } = start("<a-box></a-box>");
      const lost = vi.fn();
      scene.listen();
      if (isToldFirst) browser.see(false);
      vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementationOnce(function (this: HTMLCanvasElement) {
        this.addEventListener("webglcontextlost", lost);
        return fakeContext(this);
      } as unknown as HTMLCanvasElement["getContext"]);
      scene.takeOver(scene.state());
      scene.begin();
      if (!isToldFirst) browser.see(false);
      expect(lost).toHaveBeenCalledTimes(1);
      expect(canvasesIn(host)).toBe(1);
    }
  });

  it("names a group above all its parts, which never cover it", () => {
    const parts = `<a-box position="0 1 0" height="3"></a-box><a-sphere position="1 3 0"></a-sphere>`;
    const { host, scene } = start(`<a-entity label="Car">${parts}</a-entity>`);
    scene.stand();
    run(2);
    expect(namesSeen(host)).toEqual(["Car"]);
    const heightOf = (inside: string) => {
      const { host: other, scene: next } = start(inside);
      next.stand();
      run(2);
      return Number(other.querySelector("span")?.style.transform.match(/, ([\d.]+)px/)?.[1]);
    };
    expect(heightOf(`<a-entity label="Car">${parts}</a-entity>`)).toBeLessThan(heightOf(parts.replace("<a-sphere", `<a-sphere label="Car"`)));
  });

  it("hides every name behind a wall, however many there are", () => {
    const names = Array.from({ length: 300 }, (_, index) => `<a-sphere radius="0.01" label="${index}" position="${(index % 20) - 9.5} ${Math.floor(index / 20) * 0.6 + 0.5} 0"></a-sphere>`).join("");
    const { host, scene } = start(`${names}<a-box width="40" height="30" depth="0.1" position="0 5 4"></a-box>`);
    scene.begin();
    run(400);
    expect(frames).toHaveLength(0);
    expect(namesSeen(host)).toEqual([]);
  });

  it("names nothing that is out of the picture or behind the eye", () => {
    const far = Array.from({ length: 5 }, (_, index) => `<a-box label="${index}" position="${index * 4 - 8} 0 ${index * 4 - 8}"></a-box>`).join("");
    const { host, scene, room } = start(far);
    scene.stand();
    scene.listen();
    browser.see(true);
    vi.advanceTimersByTime(300);
    run(60);
    expect(namesSeen(host)).toHaveLength(5);
    for (let i = 0; i < 4; i += 1) room.dispatchEvent(new WheelEvent("wheel", { deltaY: -100, ctrlKey: true }));
    run(60);
    expect(namesSeen(host)).toEqual(["1", "2"]);
  });

  it("lets the light come up where nothing else moves, or has it at once", () => {
    const inside = `<a-box animation="property: rotation; to: 0 360 0; loop: true"></a-box>`;
    const { scene } = start(inside);
    run(30);
    const state = scene.state();
    scene.hold();
    run(1);
    const lights = [true, false].map((lightComes) => {
      const { scene: next } = start(inside, { isStill: true, lightComes });
      next.takeOver(state);
      const { yaw, center } = next.state();
      const first = sent.get("lit")?.at(-1);
      next.begin();
      run(10);
      const later = sent.get("lit")?.at(-1);
      run(200);
      expect(next.state()).toMatchObject({ yaw, center, lit: 1 });
      expect(frames).toHaveLength(0);
      return [first, later];
    });
    expect(lights).toEqual([[0, expect.any(Number)], [1, 1]]);
    expect(lights[0][1]).toBeGreaterThan(0);
    expect(lights[0][1]).toBeLessThan(1);
  });

  it("shows what an animation brings in when nothing may move", () => {
    const { host, scene } = start(`<a-box label="A" position="0 0 0" animation="property: position; from: 0 0 0; to: 2 0 0"></a-box>`, { isStill: true });
    scene.stand();
    run(3);
    const { host: there, scene: still } = start(`<a-box label="A" position="2 0 0"></a-box>`, { isStill: true });
    still.stand();
    run(3);
    expect(host.querySelector("span")?.style.transform).toBe(there.querySelector("span")?.style.transform);
    expect(scene.state().center).toEqual(still.state().center);
  });

  it("keeps what stands on the ground there while the ground rises", () => {
    const { host, scene } = start(`<a-surface id="land" animation="property: position; to: 0 6 0; dur: 300">0 4 0\n0 4 0\n</a-surface><a-entity on="#land"><a-text value="A"></a-text></a-entity>`);
    scene.stand();
    run(1);
    const place = () => Number(host.querySelector("span")?.style.transform.match(/, ?([\d.-]+)px/)?.[1]);
    const before = place();
    run(60);
    expect(place()).toBeLessThan(before - 30);
  });

  it("stands complete at once when a reply is opened again", () => {
    const { scene } = start("<a-box></a-box>");
    scene.stand();
    run(3);
    expect(scene.state().lit).toBe(1);
    expect(scene.waiting()).toBe(0);
    expect(frames).toHaveLength(0);
  });

  it("gives its context back out of view and opens none for one that is only scrolled past", () => {
    const { host } = start("<a-box></a-box>");
    run(5);
    expect(opened).toHaveLength(1);
    browser.see(false);
    expect(canvasesIn(host)).toBe(1);
    expect(host.contains(opened[0])).toBe(false);
    for (let i = 0; i < 5; i += 1) {
      browser.see(true);
      vi.advanceTimersByTime(100);
      run();
      browser.see(false);
    }
    expect(opened).toHaveLength(1);
  });

  it("draws again when it stays in view after something changed", () => {
    const { host, scene, element } = start("<a-box></a-box>");
    run(5);
    browser.see(false);
    scene.read(element, false);
    expect(scene.waiting()).toBe(0);
    browser.see(true);
    vi.advanceTimersByTime(300);
    run(2);
    expect(opened).toHaveLength(2);
    expect(canvasesIn(host)).toBe(1);
  });

  it("draws nothing before it was ever seen, but opens when it is", () => {
    const { scene } = start("<a-box></a-box>");
    scene.listen();
    run(5);
    browser.see(false);
    expect(opened).toHaveLength(0);
    browser.see(true);
    run(5);
    expect(opened).toHaveLength(1);
  });

  it("survives a lost context, and stops asking for one after three", () => {
    const { host } = start("<a-box></a-box>");
    run(2);
    for (let i = 0; i < 5; i += 1) {
      loseContext(host);
      run(2);
      expect(canvasesIn(host)).toBe(1);
    }
    expect(opened).toHaveLength(3);
  });

  it("draws without WebGL on a canvas of its own when the shaders do not work", () => {
    canLink = false;
    const { host } = start("<a-box></a-box>");
    run(2);
    expect(opened).toHaveLength(1);
    expect(canvasesIn(host)).toBe(1);
    expect(host.contains(opened[0])).toBe(false);
  });

  it("gives its context back when it ends", () => {
    const { scene } = start("<a-box></a-box>");
    run(2);
    const lost = vi.fn();
    opened[0].addEventListener("webglcontextlost", lost);
    scene.end();
    expect(lost).toHaveBeenCalledTimes(1);
  });

  it("shows only one of two names in the same place", () => {
    const { host } = start(`<a-box position="-3 0 0"></a-box><a-box position="3 0 0"></a-box><a-text value="A" position="0 2 0"></a-text><a-text value="B" position="0.01 2 0"></a-text>`);
    run(100);
    expect([...host.querySelectorAll("span")].map((sign) => sign.style.opacity).sort()).toEqual(["0", "1"]);
  });

  it("does not read a whole book to a screen reader", () => {
    const { scene, room } = start(Array.from({ length: 100 }, (_, index) => `<a-box label="${`${index} `.repeat(60)}"></a-box>`).join(""));
    scene.listen();
    expect(room.getAttribute("aria-label")?.length).toBe(2000);
  });

  it("keeps its name for a screen reader when a script changes something in it", () => {
    const { host, scene, element, room } = start("<a-box></a-box>");
    host.title = "A living room";
    scene.listen();
    expect(host.hasAttribute("title")).toBe(false);
    element.innerHTML = `<a-box label="Sofa"></a-box>`;
    scene.read(element, false);
    expect(room.getAttribute("aria-label")).toBe("A living room. Sofa");
  });

  it("is never without a name", () => {
    const { scene, room } = start("<a-box></a-box>");
    scene.listen();
    expect(room.getAttribute("aria-label")).toBe("3D");
  });

  it("is only its title while nothing is drawn in it", () => {
    const { host, scene, element } = start("<a-teapot></a-teapot><a-light></a-light>");
    host.title = "A teapot";
    scene.read(element, false);
    expect(host.getAttribute("data-empty-scene")).toBe("A teapot");
    const written = vi.spyOn(host, "setAttribute");
    scene.listen();
    scene.read(element, false);
    expect(written).not.toHaveBeenCalled();
    element.innerHTML = "<a-box></a-box>";
    scene.read(element, false);
    expect(host.hasAttribute("data-empty-scene")).toBe(false);
  });

  it("does not call a scene empty while it is written", () => {
    const { host, scene, element } = start("<a-light></a-light>");
    host.removeAttribute("data-empty-scene");
    scene.read(element, true);
    expect(host.hasAttribute("data-empty-scene")).toBe(false);
  });

  it("ends a long name in dots and leaves a short one as it is", () => {
    vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockImplementation(function (this: HTMLElement) {
      return (this.textContent ?? "").length * 7;
    });
    const { host } = start(`<a-box label="Sofa"></a-box><a-box label="${"The Sun, a star. ".repeat(5)}"></a-box>`);
    run(3);
    const [short, long] = [...host.querySelectorAll<HTMLElement>("span")];
    expect(short.style.textOverflow).toBe("");
    expect(long.style.textOverflow).toBe("ellipsis");
  });

  it("leaves nothing behind", () => {
    const targets = [document, browser.scale].map((target) => ({ added: vi.spyOn(target, "addEventListener"), removed: vi.spyOn(target, "removeEventListener") }));
    const { host, scene } = start("<a-box></a-box>");
    scene.listen();
    browser.see(true);
    run(2);
    browser.scale.dispatchEvent(new Event("change"));
    scene.end();
    expect(host.childElementCount).toBe(0);
    for (const { added, removed } of targets) {
      const typesOf = ({ mock }: { mock: { calls: unknown[][] } }) => mock.calls.map(([type]) => type).sort();
      expect(added).toHaveBeenCalled();
      expect(typesOf(removed)).toEqual(typesOf(added));
    }
    frames = [];
    scene.repaint();
    expect(frames).toHaveLength(0);
  });

  it("draws again when it comes to a screen with other points", () => {
    const { scene } = start("<a-box></a-box>");
    scene.stand();
    run(5);
    expect(frames).toHaveLength(0);
    browser.scale.dispatchEvent(new Event("change"));
    expect(frames).toHaveLength(1);
  });

  it("shows its names as text and takes them away with their shape", () => {
    const { host, scene, element } = start(`<a-box label="<b>A</b>"></a-box><a-bars rows="x, y">1\n2</a-bars>`);
    run(60);
    expect([...host.querySelectorAll("span")].map((sign) => sign.textContent)).toEqual(["x", "y", "<b>A</b>"].sort((a) => (a.startsWith("<") ? -1 : 1)));
    element.innerHTML = "<a-box></a-box>";
    scene.read(element, false);
    run(2);
    expect(host.querySelectorAll("span")).toHaveLength(0);
  });

  it("shows the same names after a script moved something as when it is opened like that", () => {
    const boxes = (height: number) => `<a-sphere radius="0.05" label="A"></a-sphere><a-sphere radius="0.05" label="B" position="0 ${height} 0"></a-sphere><a-box position="6 0 0"></a-box>`;
    const seen = Array.from({ length: 20 }, (_, step) => {
      const moved = start(boxes(0));
      moved.scene.stand();
      run(100);
      moved.element.innerHTML = boxes(step / 10);
      moved.scene.read(moved.element, false);
      run(200);
      const opened = start(boxes(step / 10));
      opened.scene.stand();
      run(100);
      expect(namesSeen(moved.host)).toEqual(namesSeen(opened.host));
      return namesSeen(opened.host).length;
    });
    expect(new Set(seen)).toEqual(new Set([1, 2]));
  });
});

describe("a hand on a scene", () => {
  const startHand = (inside = "<a-box></a-box>") => {
    const parts = start(inside);
    parts.room.setPointerCapture = () => {};
    parts.scene.stand();
    parts.scene.listen();
    browser.see(true);
    vi.advanceTimersByTime(300);
    run(3);
    return { ...parts, send: (type: string, values: PointerEventInit) => parts.room.dispatchEvent(pointer(type, values)) };
  };

  it("turns it with the first button only", () => {
    const { scene, send } = startHand();
    const { yaw } = scene.state();
    send("pointerdown", { button: 2, buttons: 2, clientX: 100, clientY: 100 });
    send("pointermove", { buttons: 2, clientX: 200, clientY: 100 });
    expect(scene.state().yaw).toBe(yaw);
    send("pointerdown", { button: 0, buttons: 1, clientX: 100, clientY: 100 });
    send("pointermove", { buttons: 1, clientX: 200, clientY: 100 });
    expect(scene.state().yaw).toBeLessThan(yaw);
  });

  it("turns by itself no more once somebody has taken it", () => {
    const { scene, room } = start("<a-box></a-box>");
    room.setPointerCapture = () => {};
    scene.listen();
    browser.see(true);
    run(10);
    room.dispatchEvent(pointer("pointerdown", { button: 0, buttons: 1, clientX: 100, clientY: 100 }));
    room.dispatchEvent(pointer("pointerup", { clientX: 100, clientY: 100 }));
    const { yaw } = scene.state();
    scene.begin();
    run(100);
    expect(scene.state().yaw).toBe(yaw);
  });

  it("goes back to its size with a double click", () => {
    const { host, room } = startHand(`<a-box label="A"></a-box><a-box position="4 0 0"></a-box>`);
    const place = () => {
      run(60);
      return host.querySelector("span")?.style.transform;
    };
    const before = place();
    room.dispatchEvent(new WheelEvent("wheel", { deltaY: 40, ctrlKey: true }));
    expect(place()).not.toBe(before);
    room.dispatchEvent(new MouseEvent("dblclick"));
    expect(place()).toBe(before);
  });

  it("lets go when the button was released outside of the window", () => {
    const { scene, send } = startHand();
    send("pointerdown", { button: 0, buttons: 1, clientX: 100, clientY: 100 });
    send("pointermove", { buttons: 0, clientX: 120, clientY: 100 });
    const { yaw } = scene.state();
    send("pointermove", { buttons: 0, clientX: 300, clientY: 100 });
    expect(scene.state().yaw).toBe(yaw);
  });

  it("gives a shape one click, in the form A-Frame has", () => {
    const { element, host, send, room } = startHand(`<a-box width="4" height="4" depth="4"></a-box>`);
    const onShape = vi.fn();
    const onHost = vi.fn();
    element.firstElementChild?.addEventListener("click", onShape);
    host.addEventListener("click", onHost);
    send("pointerdown", { button: 0, buttons: 1, clientX: 300, clientY: 150 });
    send("pointerup", { clientX: 300, clientY: 150 });
    room.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    expect(onShape).toHaveBeenCalledTimes(1);
    expect(onShape.mock.calls[0][0].detail).toMatchObject({ copy: 0, intersection: { point: { x: expect.any(Number) } } });
    expect(onHost).not.toHaveBeenCalled();
    send("pointerdown", { button: 0, buttons: 1, clientX: 270, clientY: 150 });
    send("pointermove", { buttons: 1, clientX: 300, clientY: 150 });
    send("pointerup", { clientX: 300, clientY: 150 });
    expect(onShape).toHaveBeenCalledTimes(1);
  });

  it("says what a part without a name is a part of", () => {
    const { host, send } = startHand(`<a-entity title="A red car"><a-box width="3" height="3" depth="3"></a-box></a-entity>`);
    send("pointermove", { clientX: 300, clientY: 150 });
    expect([...host.querySelectorAll("div")].map(({ textContent }) => textContent)).toContain("A red car");
  });

  it("leaves the wheel to the chat unless Ctrl is held", () => {
    const { room } = startHand();
    const wheel = (ctrlKey: boolean) => !room.dispatchEvent(new WheelEvent("wheel", { deltaY: 100, ctrlKey, cancelable: true }));
    expect([wheel(false), wheel(true)]).toEqual([false, true]);
  });
});

describe("the script of a page with a scene", () => {
  let observers: MutationObserver[];
  let listeners: AbortController;
  beforeEach(() => {
    observers = [];
    listeners = new AbortController();
    const listen = window.addEventListener.bind(window);
    vi.stubGlobal("addEventListener", (type: string, listener: EventListener, options?: object) => listen(type, listener, { ...options, signal: listeners.signal }));
    const Real = MutationObserver;
    vi.stubGlobal(
      "MutationObserver",
      class extends Real {
        constructor(callback: MutationCallback) {
          super(callback);
          observers.push(this);
        }
      },
    );
  });
  const startOn = async (inside: string, setup = { isStill: false, arrives: true }, before?: Element) => {
    const element = parseScene(inside);
    if (before) element.before(before);
    vi.stubGlobal("CanvasRenderingContext2D", class {});
    vi.stubGlobal("requestAnimationFrame", (draw: (at: number) => void) => frames.push(draw));
    startPage(setup);
    window.dispatchEvent(new Event("load"));
    browser.see(true);
    run(5);
    return { element, names: () => [...element.querySelectorAll("span")].map((sign) => sign.textContent) };
  };
  afterEach(() => {
    // A page watches its document for as long as it lives, and here all pages share one.
    for (const observer of observers) observer.disconnect();
    listeners.abort();
    vi.unstubAllGlobals();
  });
  const heard = async () => {
    for (let i = 0; i < 4; i += 1) await Promise.resolve();
    run(3);
  };

  it.each([
    ["written anew", (scene: Element) => (scene.innerHTML = `<a-box label="B"></a-box>`)],
    ["added to as text", (scene: Element) => (scene.innerHTML += `<a-box label="B" position="4 0 0"></a-box>`)],
  ])("keeps its picture when a script has %s what is in it", async (_, change) => {
    const { element, names } = await startOn(`<a-sphere label="A"></a-sphere>`, { isStill: false, arrives: false });
    change(element);
    await heard();
    expect(names().at(-1)).toBe("B");
    expect(new Set(names()).size).toBe(names().length);
    expect(element.querySelectorAll("canvas")).toHaveLength(1);
    expect(element.querySelectorAll("canvas")[0]).toBe(opened[0]);
  });

  it("empties when a script takes everything out", async () => {
    const { element } = await startOn(`<a-box></a-box>`, { isStill: false, arrives: false });
    element.innerHTML = "";
    await heard();
    expect(element.hasAttribute("data-empty-scene")).toBe(true);
    expect(canvasesIn(element)).toBe(1);
  });

  it("draws a scene that comes later and ends one that goes", async () => {
    const { element } = await startOn("<a-box></a-box>", { isStill: false, arrives: false });
    const lost = vi.fn();
    element.querySelector("canvas")?.addEventListener("webglcontextlost", lost);
    const next = document.createElement("a-scene");
    next.innerHTML = `<a-box label="New"></a-box>`;
    element.replaceWith(next);
    await heard();
    browser.see(true);
    run(3);
    expect(lost).toHaveBeenCalled();
    expect(canvasesIn(element)).toBe(0);
    expect(canvasesIn(next)).toBe(1);
    expect(next.querySelector("span")?.textContent).toBe("New");
  });

  it("hears what the page's scripts change, all changes of one script together", async () => {
    const { element, names } = await startOn(`<a-box label="A"></a-box>`);
    expect(names()).toEqual(["A"]);
    element.firstElementChild?.setAttribute("label", "B");
    element.append(document.createElement("a-sphere"));
    await Promise.resolve();
    await Promise.resolve();
    run(2);
    expect(names()).toEqual(["B"]);
  });

  const say = (data: object, source: Window | null = window) => window.dispatchEvent(new MessageEvent("message", { source, data }));

  it("goes on only when the app says so, and draws again when the looks change", async () => {
    await startOn("<a-box></a-box>");
    run(400);
    say({ type: "clear" }, null);
    expect(frames).toHaveLength(0);
    say({ type: "clear" });
    expect(frames).toHaveLength(1);
    run(400);
    expect(frames).toHaveLength(0);
    say({ type: "looks" });
    expect(frames).toHaveLength(1);
  });

  it("goes on where the app's copy is", async () => {
    const named = `<a-box label="A"></a-box>`;
    const { scene } = start(named);
    run(100);
    const { element } = await startOn(named);
    say({ type: "go", scenes: [scene.state()] });
    expect(element.querySelector("span")?.style.opacity).toBe("0.86");
  });

  it("stands at once in a page that is only opened again, and moves what moves by itself", async () => {
    const again = { isStill: false, arrives: false };
    await startOn("<a-box></a-box>", again);
    expect(frames).toHaveLength(0);
    await startOn(`<a-box animation="to: 0 360 0; loop: true"></a-box>`, again);
    run(400);
    expect(frames).toHaveLength(1);
  });

  it("knows the ways of A-Frame's scripts", async () => {
    await startOn("<a-box></a-box>");
    expect(window).toHaveProperty("AFRAME.registerComponent");
  });

  it("does not read again because of its own names and pictures", async () => {
    await startOn(`<a-box label="A"></a-box>`, { isStill: false, arrives: false });
    run(400);
    await Promise.resolve();
    expect(frames).toHaveLength(0);
  });

  it("takes what the page lays over a scene off it, as the draft does", async () => {
    document.body.innerHTML = `<div id="bar" style="position:absolute;top:0">Turn</div>`;
    const bar = document.body.firstElementChild as HTMLElement;
    const { element } = await startOn("<a-box></a-box>", { isStill: false, arrives: false }, bar);
    expect(element.parentElement).toBe(bar.parentElement);
    expect(bar.style.position).toBe("relative");
  });
});
