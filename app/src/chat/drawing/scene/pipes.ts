import { clamp, mapVector, throughPoints, type Vector } from "./numbers";

/** Tubes and springs: places along a line, and the numbers a pipe through them is built from. */

interface Pipe {
  shift: Vector;
  halfSize: Vector;
  measures: number[];
}

const range = (places: Vector[], pick: (...values: number[]) => number): Vector => mapVector([0, 1, 2], (axis) => pick(...places.map((place) => place[axis])));

/** The pipe lies around its own middle, so that it can be touched and placed like every other shape. */
export function pipeThrough(places: Vector[], radius: number): Pipe {
  const line: Vector[] = places.length < 2 ? [[0, 0, 0], [0, 0.001, 0]] : places;
  const low = range(line, Math.min);
  const high = range(line, Math.max);
  const shift = mapVector(low, (value, axis) => (value + high[axis]) / 2);
  return {
    shift,
    halfSize: mapVector(low, (value, axis) => (high[axis] - value) / 2 + radius),
    measures: [radius, ...line.flatMap((place) => place.map((value, axis) => +(value - shift[axis]).toFixed(3)))],
  };
}

const PLACES_PER_TURN = 16;
export function springPlaces({ turns, radius }: { turns: number; radius: number }, height: number): Vector[] {
  const steps = Math.ceil(turns * PLACES_PER_TURN);
  return Array.from({ length: steps + 1 }, (_, step) => {
    const share = step / steps;
    const angle = share * turns * 2 * Math.PI;
    return [Math.cos(angle) * radius, (share - 0.5) * height, Math.sin(angle) * radius];
  });
}

/** A smooth line through all of these places. */
export function smoothPlaces(places: Vector[]): Vector[] {
  if (places.length < 3) return places;
  const steps = clamp(Math.round(240 / places.length), 2, 10);
  const at = (index: number, axis: number) => places[clamp(index, 0, places.length - 1)][axis];
  return Array.from({ length: (places.length - 1) * steps + 1 }, (_, step) => {
    const index = Math.min(places.length - 2, Math.floor(step / steps));
    const share = step / steps - index;
    return mapVector([0, 1, 2], (axis) => throughPoints(at(index - 1, axis), at(index, axis), at(index + 1, axis), at(index + 2, axis), share));
  });
}
