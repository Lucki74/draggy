/** How each kind of thing arrives, in the draft and in the finished page. Only transform, opacity and dashes move,
 * and the page's own attributes stay as they are. */

export const EASE_OUT = "cubic-bezier(.23,1,.32,1)";
const EASE_BAR = "cubic-bezier(.2,1.12,.4,1)";
const EASE_ARC = "cubic-bezier(.4,.2,.5,.9)";

/** Longer lines rise as one, or their last word would come far behind the text. */
const MOST_WORDS = 14;
const LONGEST_WORD = 24;
const MOST_SHAPES = 400;
const SHAPES = "rect,line,polyline,polygon,path,circle,ellipse,text,image,use";
/** Things to press come as one piece, whatever is written on them. */
const BUTTONS = "[role=button], .btn, .button";
const NOT_DRAWN = "defs,clipPath,mask,pattern,symbol,marker";

export type Play = (element: Element, frames: Keyframe[], milliseconds: number, delay?: number, easing?: string, composite?: CompositeOperation) => Animation;

/** How long after the start a shape comes, by the place it has on the screen. */
type DelayAt = (place: DOMRect) => number;
type Arrival = (element: Element, delay: number) => void;

export interface Moves {
  /** Moves an element, and remembers it until it stands. */
  play: Play;
  /** Lets an element and what is in it arrive, each part in its own way. */
  arrive(root: Element, delay?: number, options?: { mayChange: boolean }): void;
  /** A container that is there before what is in it. */
  open(container: Element): void;
  /** Bars grow, lines draw themselves, points pop and words fade in. */
  drawShapes(root: Element, delayAt: DelayAt, delay?: number, isCalm?: boolean): void;
  /** Everything stands where it belongs at once. */
  finish(): void;
}

interface Baseline {
  /** Where the bars stand: the bottom edge most of them share, or the left one. */
  edge: number;
  isUpright: boolean;
  isShared: boolean;
}

const hasColor = (color: string) => color !== "" && color !== "transparent" && !/^rgba.*, 0\)$/.test(color);
const boxOf = (shape: Element): DOMRect | null => {
  try {
    return (shape as SVGGraphicsElement).getBBox();
  } catch {
    // silent-ok: some engines measure nothing that is not laid out. Such a shape fades in.
    return null;
  }
};
const lengthOf = (shape: Element): number => {
  try {
    return (shape as SVGGeometryElement).getTotalLength();
  } catch {
    // silent-ok: a path without a way has no length. It fades in.
    return 0;
  }
};
const around = (x: number, y: number, scale: string) => `translate(${x}px,${y}px) ${scale} translate(${-x}px,${-y}px)`;

function mostCommon(values: number[]): { value: number; count: number } {
  const counts = new Map<number, number>();
  for (const value of values) counts.set(Math.round(value), (counts.get(Math.round(value)) ?? 0) + 1);
  const [value, count] = [...counts].sort((a, b) => b[1] - a[1])[0] ?? [0, 0];
  return { value, count };
}

function findBaseline(boxes: DOMRect[]): Baseline {
  const bars = boxes.filter((box) => box.width > 1 && box.height > 1);
  const bottom = mostCommon(bars.map((box) => box.y + box.height));
  const left = mostCommon(bars.map((box) => box.x));
  const isUpright = bottom.count >= left.count;
  const { value, count } = isUpright ? bottom : left;
  return { edge: value, isUpright, isShared: count > 1 };
}

export function createMoves(view: Window & typeof globalThis): Moves {
  const { document, performance } = view;
  const running = new Set<Animation>();
  const putBack = new Set<() => void>();
  /** Until when the arcs of a drawing are busy: a ring fills once round. */
  const arcsBusyUntil = new WeakMap<Element, number>();
  const styleOf = (element: Element) => view.getComputedStyle(element);

  const play: Play = (element, frames, milliseconds, delay = 0, easing = EASE_OUT, composite = "replace") => {
    const animation = element.animate(frames, { duration: milliseconds, delay, easing, composite, fill: "backwards" });
    running.add(animation);
    animation.onfinish = animation.oncancel = () => running.delete(animation);
    return animation;
  };

  const fadeIn = (element: Element, delay: number, milliseconds = 280) =>
    play(element, [{ opacity: 0 }, { opacity: 1 }], milliseconds, delay, "linear");
  const rise = (element: Element, delay: number) =>
    play(element, [{ opacity: 0, transform: "translateY(4px)" }, { opacity: 1, transform: "none" }], 320, delay);
  const stretch = (element: Element, delay: number, isUpright: boolean) => {
    const transformOrigin = isUpright ? "50% 100%" : "0 50%";
    return play(element, [{ transform: isUpright ? "scaleY(0)" : "scaleX(0)", transformOrigin }, { transform: "none", transformOrigin }], 420, delay);
  };

  /** One word after another. Once they stand, the words are one text again. */
  const speakWords = (element: Element, delay: number) => {
    const texts = [...element.childNodes].filter((node): node is Text => node.nodeType === 3 && (node as Text).data.trim() !== "");
    const words = texts.flatMap((text) => text.data.trim().split(/\s+/));
    if (words.length > MOST_WORDS || words.some((word) => word.length > LONGEST_WORD)) {
      rise(element, delay);
      return;
    }
    let spoken = 0;
    for (const text of texts) {
      const line = document.createElement("draggy-words");
      let last: Animation | undefined;
      for (const piece of text.data.split(/(\s+)/)) {
        if (!piece.trim()) {
          line.append(piece);
          continue;
        }
        const word = document.createElement("draggy-word");
        word.textContent = piece;
        line.append(word);
        last = fadeIn(word, delay + 45 * spoken++, 260);
      }
      text.replaceWith(line);
      const restore = () => {
        if (putBack.delete(restore)) line.replaceWith(text);
      };
      putBack.add(restore);
      last?.finished.then(restore, restore);
    }
  };

  const growBar = (shape: Element, box: DOMRect, { isUpright }: Baseline, delay: number) => {
    const at = (size: number) => (isUpright ? around(0, box.y + box.height, `scaleY(${size})`) : around(box.x, 0, `scaleX(${size})`));
    play(shape, [{ transform: at(0) }, { transform: at(1) }], 340, delay, EASE_BAR);
  };

  const popPoint = (shape: Element, box: DOMRect, delay: number) => {
    const at = (size: number) => around(box.x + box.width / 2, box.y + box.height / 2, `scale(${size})`);
    play(shape, [{ transform: at(0) }, { transform: at(1) }], 340, delay);
  };

  /** An arc of a ring runs to its length, and the next arc waits for it. */
  const runArc = (shape: Element, drawing: Element, dashes: string, delay: number) => {
    const whole = Number(shape.getAttribute("pathLength")) || 1;
    const now = performance.now();
    const milliseconds = Math.max(120, 700 * Math.min(1, parseFloat(dashes) / whole));
    const start = Math.max(now + delay, arcsBusyUntil.get(drawing) ?? 0);
    arcsBusyUntil.set(drawing, start + milliseconds);
    // A round end shows as a dot even where the arc has no length yet.
    if (start - now > 1) play(shape, [{ opacity: 0 }, { opacity: 0 }], start - now);
    play(shape, [{ strokeDasharray: `0px ${whole}px` }, { strokeDasharray: dashes }], milliseconds, start - now, EASE_ARC);
  };

  const drawLine = (shape: Element, length: number, delay: number, isCalm: boolean) => {
    const strokeDasharray = `${length}px ${length}px`;
    const milliseconds = isCalm ? Math.min(900, 300 + length * 0.8) : 340;
    play(shape, [{ strokeDasharray, strokeDashoffset: `${length}px` }, { strokeDasharray, strokeDashoffset: "0px" }], milliseconds, delay);
  };

  const drawShapes: Moves["drawShapes"] = (root, delayAt, base = 0, isCalm = false) => {
    const shapes = [root, ...root.querySelectorAll("*")].filter((shape) => shape.matches(SHAPES) && !shape.closest(NOT_DRAWN)).slice(0, MOST_SHAPES);
    let drawing = root;
    for (let owner = (root as SVGElement).ownerSVGElement; owner; owner = owner.ownerSVGElement) drawing = owner;
    const drawingWidth = drawing.getBoundingClientRect().width;
    const bars = [...drawing.querySelectorAll("rect")].slice(0, MOST_SHAPES).map(boxOf);
    const baseline = findBaseline(bars.filter((box) => box !== null));

    for (const shape of shapes) {
      const box = boxOf(shape);
      const place = shape.getBoundingClientRect();
      const delay = base + delayAt(place);
      const style = styleOf(shape);
      const isInPlace = style.transform === "none" && !shape.hasAttribute("transform");
      const edge = box && (baseline.isUpright ? box.y + box.height : box.x);
      const isBar = shape.localName === "rect" && isInPlace && baseline.isShared && place.width < drawingWidth * 0.9;
      const isLine = shape.localName === "line" || (/^(polyline|path)$/.test(shape.localName) && style.fill === "none");

      if (box && edge !== null && isBar && Math.abs(edge - baseline.edge) < 1.5) growBar(shape, box, baseline, delay);
      else if (box && shape.hasAttribute("pathLength") && style.strokeDasharray !== "none") runArc(shape, drawing, style.strokeDasharray, delay);
      else if (box && isLine && style.stroke !== "none" && style.strokeDasharray === "none" && lengthOf(shape) > 0) drawLine(shape, lengthOf(shape), delay, isCalm);
      else if (box && /^(circle|ellipse)$/.test(shape.localName) && isInPlace && style.fill !== "none") popPoint(shape, box, delay);
      else play(shape, [{ opacity: 0 }, { opacity: style.opacity }], 260, delay);
    }
  };

  /** A whole drawing comes from left to right. */
  const drawAcross: Arrival = (drawing, delay) => {
    const whole = drawing.getBoundingClientRect();
    drawShapes(drawing, (place) => (whole.width ? ((place.left - whole.left) / whole.width) * 260 : 0), delay, true);
  };

  const hasPaint = (element: Element) => {
    const { backgroundColor, backgroundImage } = styleOf(element);
    return hasColor(backgroundColor) || backgroundImage !== "none";
  };

  /** An empty box with a colour is a bar, if it says how long it is. */
  const arriveEmpty = (box: Element): Arrival => {
    const written = box.getAttribute("style") ?? "";
    if (hasPaint(box)) {
      const standsOnFloor = box.parentElement !== null && /end/.test(styleOf(box.parentElement).alignItems);
      if (/height:\s*[\d.]+(%|px)/.test(written) && standsOnFloor) return (element, delay) => stretch(element, delay, true);
      if (/width:\s*[\d.]+%/.test(written)) return (element, delay) => stretch(element, delay, false);
    }
    return fadeIn;
  };

  /** The way an element comes as a whole, or null when its parts come one by one. */
  const arrivalOf = (element: Element, mayChange: boolean): Arrival | null => {
    const name = element.localName;
    if (name === "svg") return drawAcross;
    if (element.closest("svg")) return (shape, delay) => drawShapes(shape, () => 0, delay, true);
    if (name === "hr") return (line, delay) => stretch(line, delay, false);
    if (/^(input|select|textarea|button|img|canvas|video|picture|meter|progress|pre)$/.test(name)) return fadeIn;
    if (element.matches(BUTTONS)) return fadeIn;
    if (/^(tr|li|dt|dd|option)$/.test(name)) return rise;
    const hasText = [...element.childNodes].some((node) => node.nodeType === 3 && (node as Text).data.trim() !== "");
    if (hasText) return mayChange ? speakWords : rise;
    return element.children.length ? null : arriveEmpty(element);
  };

  const arrive: Moves["arrive"] = (root, delay = 0, { mayChange } = { mayChange: true }) => {
    const arrivals: [Element, Arrival][] = [];
    const collect = (element: Element) => {
      const arrival = arrivalOf(element, mayChange);
      if (arrival) arrivals.push([element, arrival]);
      if (!arrival || arrival === speakWords) [...element.children].forEach(collect);
    };
    collect(root);
    // Many parts come closer together, so that the last one is not late.
    const gap = Math.min(50, 340 / Math.max(1, arrivals.length));
    arrivals.forEach(([element, arrival], index) => arrival(element, delay + index * gap));
  };

  const open: Moves["open"] = (container) => {
    const { boxShadow, borderTopWidth, borderBottomWidth } = styleOf(container);
    if (hasPaint(container) || boxShadow !== "none" || parseFloat(borderTopWidth) > 0 || parseFloat(borderBottomWidth) > 0) fadeIn(container, 0);
  };

  const finish = () => {
    for (const animation of [...running]) animation.finish();
    for (const restore of [...putBack]) restore();
  };

  return { play, arrive, open, drawShapes, finish };
}
