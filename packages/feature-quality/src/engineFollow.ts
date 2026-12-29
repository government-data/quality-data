/**
 * Which engine a SQL source reaches is read by its listing, which saving
 * the source queues: the warning of two sources on one engine comes a
 * moment after the save. The page reads the sources again every
 * [`EVERY_MS`] until the saved source says which engine it reached (or is
 * one that never says: a files source), at most [`UP_TO_MS`].
 */

import type { EngineView } from "./sources";

export const EVERY_MS = 10_000;
export const UP_TO_MS = 120_000;

/** Whether `name` has said which engine it reaches, or never will. */
export function engineSettled(list: readonly EngineView[] | undefined, name?: string): boolean {
  if (!name || !list) return false;
  const s = list.find((v) => v.name === name);
  return !s || s.driver === "files" || Boolean(s.engine);
}

/**
 * Reads the list again (`refetch`) until {@link engineSettled} or
 * [`UP_TO_MS`]; the function it gives stops it (a page left).
 */
export function followEngine(
  refetch: () => unknown,
  name?: string,
  every = EVERY_MS,
  upTo = UP_TO_MS,
): () => void {
  const started = Date.now();
  let stopped = false;
  const timer = setInterval(() => {
    void (async () => {
      const list = (await refetch()) as readonly EngineView[] | undefined;
      if (stopped) return;
      if (engineSettled(list, name) || Date.now() - started >= upTo) stop();
    })();
  }, every);
  const stop = () => {
    stopped = true;
    clearInterval(timer);
  };
  return stop;
}
