/** The height of a drawing while it is written: it grows like something heavy, without a start and a stop for each part,
 * and never swings back. */

const PER_SECOND = 17;
const PER_SECOND_AT_THE_END = 23;
/** Nobody sees less than this. */
const CLOSE_PX = 0.3;
const CLOSE_SPEED = 4;

export interface Spring {
  to(height: number, isEnd?: boolean): void;
  /** There at once. */
  jump(height: number): void;
  end(): void;
}

export function createSpring(show: (height: number) => void): Spring {
  let height = 0;
  let goal = 0;
  let speed = 0;
  let pull = PER_SECOND;
  let frame = 0;
  let last = 0;

  const step = (now: number) => {
    const seconds = Math.min(0.25, (now - last) / 1000);
    last = now;
    // Solved exactly, so a late picture can never make it swing.
    const away = height - goal;
    const push = speed + pull * away;
    const left = Math.exp(-pull * seconds);
    height = goal + (away + push * seconds) * left;
    speed = (speed - pull * push * seconds) * left;
    if (Math.abs(goal - height) < CLOSE_PX && Math.abs(speed) < CLOSE_SPEED) return jump(goal);
    show(height);
    frame = requestAnimationFrame(step);
  };
  const jump = (to: number) => {
    cancelAnimationFrame(frame);
    frame = 0;
    speed = 0;
    height = goal = to;
    show(to);
  };
  return {
    to(next, isEnd = false) {
      goal = next;
      pull = isEnd ? PER_SECOND_AT_THE_END : PER_SECOND;
      if (frame || goal === height) return;
      last = performance.now();
      frame = requestAnimationFrame(step);
    },
    jump,
    end: () => cancelAnimationFrame(frame),
  };
}
