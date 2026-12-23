import { describe, expect, it } from "vitest";
import { createStretcher } from "../voice/stretch";

const RATE = 24000;
const tone = (seconds: number, hertz: number) =>
  Float32Array.from({ length: seconds * RATE }, (_, i) => 0.5 * Math.sin((2 * Math.PI * hertz * i) / RATE));

/** Fed in uneven pieces, as synthesis delivers it. */
function stretch(input: Float32Array<ArrayBuffer>, speed: number): number[] {
  const stretcher = createStretcher(speed, RATE);
  const out: number[] = [];
  for (let at = 0, size = 700; at < input.length; at += size, size = size === 700 ? 1920 : 700) {
    out.push(...stretcher.push(input.slice(at, at + size)));
  }
  out.push(...stretcher.flush());
  return out;
}

const pitch = (samples: number[]) => {
  let crossings = 0;
  for (let i = 1; i < samples.length; i++) if (samples[i - 1] < 0 && samples[i] >= 0) crossings++;
  return crossings / (samples.length / RATE);
};

describe("the speed of a voice", () => {
  it.each([0.9, 1.1, 1.25])("changes the length and not the pitch at %s", (speed) => {
    const out = stretch(tone(3, 180), speed);
    expect(out.length / RATE).toBeCloseTo(3 / speed, 1);
    expect(Math.abs(pitch(out) - 180)).toBeLessThan(3);
  });

  it.each([0.9, 1.25])("has no clicks or dips at %s", (speed) => {
    const out = stretch(tone(2, 180), speed);
    let jump = 0;
    for (let i = 1; i < out.length; i++) jump = Math.max(jump, Math.abs(out[i] - out[i - 1]));
    // The tone's own steepest step is 0.024.
    expect(jump).toBeLessThan(0.03);
    for (let at = 480; at + 480 < out.length; at += 480) expect(Math.max(...out.slice(at, at + 480))).toBeGreaterThan(0.45);
  });

  it("leaves the normal speed untouched", () => {
    const input = tone(0.2, 180);
    expect(createStretcher(1, RATE).push(input)).toBe(input);
  });

  it("says everything, however short", () => {
    expect(stretch(tone(0.01, 180), 1.25)).toHaveLength(240);
  });
});
