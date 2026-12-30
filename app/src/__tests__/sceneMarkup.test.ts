// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import { defaultSettings } from "../app/settings";
import { selectorIn, vectorIn } from "../chat/drawing/scene/attributes";
import { backgroundIn, createPalette } from "../chat/drawing/scene/colors";
import { describeShape, kindOf } from "../chat/drawing/scene/description";
import { LIMITS } from "../chat/drawing/scene/limits";
import { buildMesh } from "../chat/drawing/scene/meshes";
import type { ShapeDescription, ShapeKind } from "../chat/drawing/scene/shape";
import { buildSystemPrompt, type PromptProfile } from "../prompts";
import { fakeBrowser, parseScene, testScene } from "./helpers/fakeScene";

const describeFirst = (markup: string, copy = 0): ShapeDescription => {
  const element = parseScene(markup).firstElementChild as Element;
  return describeShape(element, kindOf(element) as ShapeKind, copy);
};

beforeEach(() => void fakeBrowser());

describe("a size of nothing", () => {
  it("is a very small one, or the shape could not be turned back into its own measures", () => {
    const { size, scale } = describeFirst('<a-box width="0" height="-0" depth="1e-9" scale="0 0 -1e-9"></a-box>');
    expect(size).toEqual([LIMITS.smallest, LIMITS.smallest, LIMITS.smallest]);
    expect(scale).toEqual([LIMITS.smallest, LIMITS.smallest, -LIMITS.smallest]);
  });
});

describe("an animation", () => {
  it.each([
    ["object3D.position.y", "position.y"],
    ["material.color", "color"],
    ["components.material.material.color", "color"],
    ["material.opacity", "opacity"],
    ["light.intensity", "intensity"],
    ["scale", "scale"],
  ])("of %s is one of %s", (written, property) => {
    expect(describeFirst(`<a-box animation="property: ${written}; to: 1"></a-box>`).motions).toMatchObject([{ property }]);
  });

  it("of anything else is none", () => {
    const { motions } = describeFirst(`<a-box animation="property: material.metalness; to: 1" animation__2="property: object3D.visible; to: true"></a-box>`);
    expect(motions).toHaveLength(0);
  });
});

describe("a line", () => {
  it("is moved by its own position", () => {
    expect(describeFirst(`<a-line start="0 0 0" end="2 0 0" position="0 3 1"></a-line>`).position).toEqual([1, 3, 1]);
  });
});

describe("a glow", () => {
  it("is not there for the black that A-Frame writes by default", () => {
    expect(describeFirst('<a-box color="red" emissive="#000"></a-box>')).toMatchObject({ color: "red", isGlowing: false });
    expect(describeFirst('<a-box color="red" material="emissive: #000000"></a-box>')).toMatchObject({ color: "red", isGlowing: false });
    expect(describeFirst('<a-box color="red" emissive="gold"></a-box>')).toMatchObject({ color: "gold", isGlowing: true });
  });
});

describe("numbers in an attribute", () => {
  it.each([
    ["1 2 3", [1, 2, 3]],
    ["1,2,3", [1, 2, 3]],
    ["x: 1; y: 2; z: 3", [1, 2, 3]],
    ["{x: 1, y: -2, z: 3}", [1, -2, 3]],
    ["1m 2m 3m", [1, 2, 3]],
    [".5 -.5 +2", [0.5, -0.5, 2]],
    ["1.2.3 0 0", [1.2, 0, 0]],
    [". . .", [7, 8, 9]],
    ["left 2 3", [7, 2, 3]],
    ["1 NaN 3", [1, 8, 3]],
    ["1e+2 0 0", [100, 0, 0]],
    ["1e999 0 0", [LIMITS.number, 0, 0]],
    ["-1e999 0 0", [-LIMITS.number, 0, 0]],
    ["[object Object]", [7, 8, 9]],
    ["", [7, 8, 9]],
    [null, [7, 8, 9]],
  ])("reads %j", (text, numbers) => {
    expect(vectorIn(text, [7, 8, 9])).toEqual(numbers);
  });

  it("takes one number for a whole scale", () => {
    expect(vectorIn("2", [1, 1, 1])).toEqual([2, 2, 2]);
  });
});

describe("names in an attribute", () => {
  it.each([
    ["#a", "#a"],
    [".wheel 0 1 0", ".wheel"],
    ["speed 0 60", "#speed"],
    ["*", null],
    ["#a, script", "#a"],
    ["[onclick]", null],
    ["", null],
  ])("makes a safe selector of %j", (text, selector) => {
    expect(selectorIn(text)).toBe(selector);
  });
});

describe("what one element asks for", () => {
  const numbersOf = (value: unknown): number[] => {
    if (typeof value === "number") return [value];
    return typeof value === "object" && value !== null ? Object.values(value).flatMap(numbersOf) : [];
  };
  it.each([
    `<a-box width="1e999" height="NaN" depth="-3" scale="0 0 0"></a-box>`,
    `<a-sphere radius="0" position="1e999 . x"></a-sphere>`,
    `<a-sphere radius="-1e300"></a-sphere>`,
    `<a-cylinder height="0" theta-length="0"></a-cylinder>`,
    `<a-cone radius-top="-1" radius-bottom="1e40"></a-cone>`,
    `<a-gear teeth="1e9" hole="99" rim="1e-9"></a-gear>`,
    `<a-gear teeth="-3" radius="0" depth="0"></a-gear>`,
    `<a-torus radius="0" radius-tubular="-1" arc="1e999"></a-torus>`,
    `<a-ring radius-inner="3" radius-outer="1"></a-ring>`,
    `<a-line start="1 1 1" end="1 1 1" width="1e999"></a-line>`,
    `<a-tube path="0 0 0"></a-tube>`,
    `<a-tube path="1 1 1, 1 1 1, 1 1 1" radius="0"></a-tube>`,
    `<a-tube path="${"1 2 3, ".repeat(5000)}"></a-tube>`,
    `<a-spring turns="1e9" height="1e999" radius="0"></a-spring>`,
  ])("stays finite and small: %s", (markup) => {
    const description = describeFirst(markup);
    expect(numbersOf(description).filter((value) => !Number.isFinite(value) && value !== -Infinity)).toEqual([]);
    if (!description.mesh) throw new Error("draws nothing");
    const { vertices, triangles } = buildMesh({ mesh: description.mesh, measures: description.measures }, 1);
    expect(vertices.every(Number.isFinite)).toBe(true);
    expect(triangles.length / 3).toBeLessThan(20_000);
  });

  it("keeps the wheel inside its limits", () => {
    const [teeth, radius, , hole] = describeFirst(`<a-gear teeth="1e9" hole="99"></a-gear>`).measures;
    expect(teeth).toBe(LIMITS.teeth);
    expect(hole).toBeLessThan(radius);
  });

  it.each([
    [`<a-entity geometry="primitive: cone"></a-entity>`, "cone"],
    [`<a-entity radius="1" color="red"></a-entity>`, "sphere"],
    [`<a-entity width="2" color="red"></a-entity>`, "box"],
    [`<a-entity light="type: point"></a-entity>`, "light"],
    [`<a-entity geometry="primitive: constructor"></a-entity>`, "group"],
    [`<a-entity id="ground" color="red"></a-entity>`, "group"],
  ])("knows what an entity is: %s", (markup, kind) => {
    expect(describeFirst(markup).kind).toBe(kind);
  });

  it("cuts a part out of a ball only when one is asked for", () => {
    expect(describeFirst(`<a-sphere theta-length="180"></a-sphere>`).mesh).toBe("sphere");
    expect(describeFirst(`<a-sphere theta-length="90"></a-sphere>`).mesh).toBe("dome");
  });

  it("gives every copy the next of several values", () => {
    const markup = `<a-box color="red|blue" label="A|B"></a-box>`;
    expect([0, 1, 2].map((copy) => describeFirst(markup, copy).color)).toEqual(["red", "blue", "red"]);
    expect(describeFirst(markup, 1).label).toBe("B");
    expect(describeFirst(`<a-box label="A"></a-box>`, 1).label).toBe("");
  });

  it("has no more animations than one can follow", () => {
    const many = Array.from({ length: 50 }, (_, index) => `animation__${index}="property: rotation; to: 0 90 0"`).join(" ");
    expect(describeFirst(`<a-box ${many}></a-box>`).motions).toHaveLength(LIMITS.animations);
  });

  it("gives a ring its smaller radius inside, whichever was written there", () => {
    expect(describeFirst(`<a-ring radius-inner="3" radius-outer="1"></a-ring>`).measures).toEqual([1, 3]);
  });

  it("lets a slider drive an animation", () => {
    const [motion] = describeFirst(`<a-box animation="property: position; to: 0 0 2; slider: #open 0 60"></a-box>`).motions;
    expect(motion.control).toMatchObject({ selector: "#open", low: 0, high: 60 });
  });
});

describe("colours", () => {
  it.each([
    "url(http://127.0.0.1/x.png)",
    "linear-gradient(red, blue), url(//127.0.0.1/x)",
    "u\\72l(http://127.0.0.1/x)",
    "image-set('http://127.0.0.1/x' 1x)",
    "red url(x)",
    "src(x)",
    "element(#a)",
  ])("never loads a background: %s", (text) => {
    // Even if the browser knew all of them.
    const view = { CSS: { supports: () => true } } as unknown as typeof globalThis;
    expect(backgroundIn(view, text)).toBe("");
  });

  it.each([
    ["red", "red"],
    ["color: #123456", "#123456"],
    ["123456", "#123456"],
    ["linear-gradient(#001, #024)", "linear-gradient(#001, #024)"],
    ["nocolour", ""],
  ])("takes the sky %j", (text, sky) => {
    expect(backgroundIn(window, text)).toBe(sky);
  });

  it("gives what is no colour the first one of the page", () => {
    const probe = document.createElement("i");
    const shown = vi.spyOn(window, "getComputedStyle").mockImplementation((element) => ({ color: (element as HTMLElement).style.color.startsWith("var") ? "rgb(0, 119, 187)" : "rgba(255, 0, 0, 0.5)" }) as CSSStyleDeclaration);
    const palette = createPalette(window, probe);
    expect(palette.toneOf("red")).toEqual([1, 0, 0]);
    expect(palette.opacityOf("red")).toBe(0.5);
    palette.toneOf("light green");
    expect(probe.style.color).toBe("lightgreen");
    // Three ways to write one colour, and only the last one is CSS.
    for (const text of ["0xc65d3b", "c65d3b", "#c65d3b"]) {
      probe.style.color = "";
      palette.toneOf(text);
      expect(probe.style.color).toBe("rgb(198, 93, 59)");
    }
    // It would be loaded where the page's own policy does not apply: in the app.
    palette.toneOf("var(--none, url(//127.0.0.1/x))");
    expect(probe.style.color).not.toContain("127.0.0.1");
    for (const text of ["nocolour", "inherit", "url(x)", "#12345g", ""]) expect(palette.toneOf(text)[2]).toBeCloseTo(187 / 255);
    shown.mockRestore();
  });

  it("asks the browser once for each colour, however many a scene may have", () => {
    const shown = vi.spyOn(window, "getComputedStyle").mockReturnValue({ color: "rgb(0, 0, 0)" } as CSSStyleDeclaration);
    const palette = createPalette(window, document.createElement("i"));
    // A bar has two of them.
    const colors = Array.from({ length: LIMITS.shapes * 2 }, (_, index) => `rgb(${index} 0 0)`);
    for (let picture = 0; picture < 3; picture += 1) colors.forEach(palette.toneOf);
    expect(shown).toHaveBeenCalledTimes(colors.length);
    shown.mockRestore();
  });
});

describe("the scene a small model is shown", () => {
  const promptFor = (profile: PromptProfile) =>
    buildSystemPrompt(defaultSettings, { nativeTools: true, nativeThinking: true, profile }, { webMode: "off", codeExecution: false, libraryReady: false });

  it("draws all its shapes, and stands in the compact prompt only", () => {
    const [, inside] = /```html\n<a-scene>([^]*?)<\/a-scene>\n```/.exec(promptFor("compact"))!;
    expect(testScene(inside).shapes).toHaveLength(6);
    expect(promptFor("full")).not.toContain("```html\n<a-scene>");
  });
});
