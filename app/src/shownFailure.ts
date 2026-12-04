/** A failure the user sees, named by its translation key. A worker has no tables, so it posts the
 * key and the page words it with `workerFailure`. */
export class ShownFailure extends Error {
  readonly key: string;
  readonly values: Record<string, string>;

  constructor(key: string, values: Record<string, string> = {}) {
    super(key);
    this.name = "ShownFailure";
    this.key = key;
    this.values = values;
  }
}

/** The error reply a worker posts: the key and values when the failure is Draggy's own. */
export function failureReply(error: unknown): { message: string; key?: string; values?: Record<string, string> } {
  if (error instanceof ShownFailure) return { message: error.message, key: error.key, values: error.values };
  return { message: error instanceof Error ? error.message : String(error) };
}
