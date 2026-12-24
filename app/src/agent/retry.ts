import type { SearchStep, TurnErrorKind } from "../types";
import { generateId } from "../utils";
import { classifyTurnError, isTransient } from "./turnHistory";

export const MAX_RETRIES = 5;

/** A reply that failed in a way another try can fix, such as a dropped connection or an engine still starting. */
export class TransientError extends Error {
  readonly status: number | null;

  constructor(message: string, status: number | null = null, options?: ErrorOptions) {
    super(message, options);
    this.name = "TransientError";
    this.status = status;
  }
}

export const isTransientStatus = (status: number): boolean => [408, 500, 502, 503, 504].includes(status);

/** Waits longer after each failure, up to 8 s, so a busy engine is not hammered. */
export const backoffMs = (attempt: number): number => Math.min(8000, 500 * 2 ** (attempt - 1));

/** Waits for a reply's first chunk, so a stream that dies before saying anything can be asked for again.
 * `isEarly` takes the chunks that come before the reply, such as the engine's progress with the prompt. */
export async function openStream<T>(
  source: AsyncGenerator<T, void, unknown>,
  isEarly: (chunk: T) => boolean = () => false,
): Promise<AsyncGenerator<T, void, unknown>> {
  let first: IteratorResult<T, void>;
  try {
    do first = await source.next();
    while (!first.done && isEarly(first.value));
  } catch (error) {
    if (error instanceof Error && error.name === "AbortError") throw error;
    throw new TransientError(error instanceof Error ? error.message : String(error), null, { cause: error });
  }
  return (async function* () {
    if (first.done) return;
    yield first.value;
    yield* source;
  })();
}

export interface RetryOptions {
  retries?: number;
  signal?: AbortSignal;
  /** Called before each wait with the attempt about to run, so the screen can show it. */
  onRetry?: (attempt: number, of: number, waitMs: number, error: TransientError) => void;
  sleep?: (ms: number, signal?: AbortSignal) => Promise<void>;
}

const sleepFor = (ms: number, signal?: AbortSignal) =>
  new Promise<void>((resolve, reject) => {
    const timer = setTimeout(resolve, ms);
    signal?.addEventListener(
      "abort",
      () => {
        clearTimeout(timer);
        reject(new DOMException("Aborted", "AbortError"));
      },
      { once: true },
    );
  });

/** Runs `run`, trying again after a TransientError up to `retries` more times. Anything else, and a stop, ends it at once. */
export async function withRetries<T>(run: () => Promise<T>, options: RetryOptions = {}): Promise<T> {
  const { retries = MAX_RETRIES, signal, onRetry, sleep = sleepFor } = options;
  for (let attempt = 1; ; attempt++) {
    try {
      return await run();
    } catch (error) {
      if (!(error instanceof TransientError) || attempt > retries || signal?.aborted) throw error;
      const wait = backoffMs(attempt);
      onRetry?.(attempt, retries, wait, error);
      await sleep(wait, signal);
    }
  }
}

/** Quiet retries of an engine or network failure, before anything was written. */
export const QUIET_RETRIES = 2;
export const RETRY_BACKOFF_MS = 1500;

export interface QuietRetryHooks {
  signal: AbortSignal;
  /** Whether the failed try showed anything; trying again would show it twice, or run its tool twice. */
  wroteAnything: () => boolean;
  /** Puts the retry notice on the reply, or takes it off again with an empty list. */
  showSteps: (steps: SearchStep[]) => void;
  text: (key: string) => string;
  wait: (ms: number) => Promise<void>;
  onRetry?: (kind: TurnErrorKind, attempt: number) => void;
}

/** Runs a turn, and runs it again up to `QUIET_RETRIES` times after an engine, network or rate-limit failure that
 * came before anything was written. */
export async function runWithQuietRetry<T>(run: () => Promise<T>, hooks: QuietRetryHooks): Promise<T> {
  for (let attempt = 1; ; attempt++) {
    try {
      return await run();
    } catch (error: unknown) {
      const kind = error instanceof Error && error.name !== "AbortError" ? classifyTurnError(error.message) : null;
      // A tool that ran counts as written even when it showed nothing: trying again would run it twice.
      const toolsRan = (error as { toolsRan?: boolean } | null)?.toolsRan === true;
      if (!kind || !isTransient(kind) || attempt > QUIET_RETRIES || hooks.signal.aborted || hooks.wroteAnything() || toolsRan) throw error;

      hooks.onRetry?.(kind, attempt);
      hooks.showSteps([
        {
          id: generateId(),
          type: "loading",
          content: hooks.text("turnRetrying").replace("{n}", String(attempt)).replace("{max}", String(QUIET_RETRIES)),
          isComplete: false,
        },
      ]);
      await hooks.wait(RETRY_BACKOFF_MS * attempt);
      hooks.showSteps([]);
    }
  }
}
