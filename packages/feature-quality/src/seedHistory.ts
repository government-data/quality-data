/**
 * A source's seed as its dialog shows it (decision 0110), pure: the rows a
 * step wrote in all, its hash shortened, and its state's text key.
 */

import { type SeedStep } from "./seedApi";

/** The rows of a step's tables, in all. */
export function totalRows(rows: Record<string, number>): number {
  return Object.values(rows).reduce((sum, n) => sum + n, 0);
}

/** A step's hash as a short code: its first 12 hex digits. */
export function shortHash(hash: string): string {
  return hash.replace(/^sha256:/, "").slice(0, 12);
}

/** How many steps are applied now. */
export function appliedCount(steps: SeedStep[]): number {
  return steps.filter((s) => s.state === "applied").length;
}

/** The text key of a step's state or an event. */
export function stateKey(state: string): string {
  return state === "applied" ? "quality:seed.applied" : "quality:seed.undone";
}
