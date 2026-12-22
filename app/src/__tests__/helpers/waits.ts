/** How long a find waits for a screen's first load: its reads, then its renders. Several test files at
 * once on a busy machine take seconds for that, not the testing library's one. */
export const FIRST_LOAD = { timeout: 10_000 };
