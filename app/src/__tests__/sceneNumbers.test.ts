import { describe, expect, it } from "vitest";
import { anglesOf, compose, invert, lookAt, matrixOf, mixPlacements, multiply, ONES, ORIGIN, perspective, quaternionOf, transform, type Matrix, type Placement, type Vector } from "../chat/drawing/scene/numbers";

const expectClose = (actual: ArrayLike<number>, wanted: ArrayLike<number>) => Array.from(wanted).forEach((value, index) => expect(actual[index]).toBeCloseTo(value, 4));
const IDENTITY = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];

describe("the numbers of a scene", () => {
  const turn: Vector = [0.3, -1.1, 0.7];

  it("turns in the order of A-Frame: roll, then pitch, then yaw", () => {
    const yaw = compose(ORIGIN, [0, turn[1], 0], ONES);
    const pitch = compose(ORIGIN, [turn[0], 0, 0], ONES);
    const roll = compose(ORIGIN, [0, 0, turn[2]], ONES);
    expectClose(compose(ORIGIN, turn, ONES), multiply(multiply(yaw, pitch), roll));
    expectClose(transform(compose([1, 2, 3], [0, Math.PI / 2, 0], ONES), [1, 0, 0]), [1, 2, 2]);
  });

  it("reads the three angles back from a turn", () => {
    expectClose(anglesOf(compose(ORIGIN, turn, ONES)), turn);
  });

  it("makes the same matrix from a quaternion", () => {
    const placement: Placement = [1, 2, 3, ...quaternionOf(turn), 2, 3, 4];
    expectClose(matrixOf(placement), compose([1, 2, 3], turn, [2, 3, 4]));
  });

  it("goes the shorter way round when it is half way", () => {
    const [from, to] = [-3, 3].map((yaw): Placement => [0, 0, 0, ...quaternionOf([0, yaw, 0]), 1, 1, 1]);
    // From -172 to 172 degrees it is 16 degrees over the back, not 344 past the front.
    expect(matrixOf(mixPlacements(from, to, 0.5))[10]).toBeLessThan(-0.9);
  });

  it.each<[string, Matrix]>([
    ["a placed shape", compose([1, 2, 3], turn, [2, 0.5, 4])],
    ["a view with perspective", multiply(perspective(0.6, 1.8, 0.5, 40), lookAt([4, 3, 5], [0, 1, 0]))],
  ])("undoes %s", (_, matrix) => expectClose(multiply(matrix, invert(matrix)), IDENTITY));

  it("puts what it looks at in the middle, also from straight above", () => {
    expectClose(transform(lookAt([0, 9, 0], ORIGIN), ORIGIN), [0, 0, -9]);
  });
});
