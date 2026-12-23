/** Speaks faster or slower at the same pitch, for a voice whose model has one pace. This is WSOLA:
 * short steps of the sound are crossfaded, each taken where it best continues the one before. */

const STEP_SECONDS = 0.015;
/** How far from its ideal place a step may be taken: enough for one period of a low voice. */
const SEARCH_SECONDS = 0.008;

export interface Stretcher {
  /** Takes the next audio and returns what can be played by now, which may be nothing. */
  push: (samples: Float32Array<ArrayBuffer>) => Float32Array<ArrayBuffer>;
  /** The rest, once no more audio is coming. */
  flush: () => Float32Array<ArrayBuffer>;
}

/** `speed` is how many seconds of the source are heard in one second. */
export function createStretcher(speed: number, sampleRate: number): Stretcher {
  if (speed === 1) return { push: (samples) => samples, flush: () => new Float32Array() };

  const step = Math.round(STEP_SECONDS * sampleRate);
  const search = Math.round(SEARCH_SECONDS * sampleRate);
  let source = new Float32Array();
  /** Samples of the source already let go of, in front of `source`. */
  let dropped = 0;
  let steps = 0;
  /** Where the source goes on after the last step: what the next one is matched to and fades in over. */
  let next = 0;

  /** How alike the source is at two places, whatever their loudness. */
  const likeness = (from: number, to: number) => {
    let product = 0;
    let energy = 1e-9;
    for (let i = 0; i < step; i++) {
      product += source[from + i] * source[to + i];
      energy += source[to + i] * source[to + i];
    }
    return product / Math.sqrt(energy);
  };

  return {
    push(samples) {
      const joined = new Float32Array(source.length + samples.length);
      joined.set(source);
      joined.set(samples, source.length);
      source = joined;

      const ready: Float32Array[] = [];
      for (;;) {
        const ideal = Math.round(steps * step * speed) - dropped;
        if (Math.max(ideal + search, next) + step > source.length) break;
        let best = ideal;
        if (steps > 0) {
          let highest = -Infinity;
          for (let at = Math.max(0, ideal - search); at <= ideal + search; at++) {
            const score = likeness(next, at);
            if (score > highest) {
              highest = score;
              best = at;
            }
          }
        }
        const out = new Float32Array(step);
        for (let i = 0; i < step; i++) {
          const fade = steps > 0 ? i / step : 1;
          out[i] = source[next + i] * (1 - fade) + source[best + i] * fade;
        }
        ready.push(out);
        next = best + step;
        steps++;
      }

      const spent = Math.max(0, Math.min(next, Math.round(steps * step * speed) - dropped - search));
      source = source.slice(spent);
      dropped += spent;
      next -= spent;

      const all = new Float32Array(ready.length * step);
      ready.forEach((piece, i) => all.set(piece, i * step));
      return all;
    },

    flush() {
      const rest = source.slice(Math.min(next, source.length));
      source = new Float32Array();
      return rest;
    },
  };
}
