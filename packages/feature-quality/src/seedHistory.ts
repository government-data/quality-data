/**
 * A source's seed as its dialog shows it (decision 0110), pure: the rows a
 * step wrote in all, its hash shortened, and its state's text key.
 */

import { authorName } from "./drafts";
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

/**
 * Who recorded an event, as a person reads it: the agent's calls come as
 * `updater/<machine>` (`qd config seed`), an author's as their account's
 * id, shortened as the drafts' authors are. The whole value stays in the
 * cell's title.
 */
export function recordedBy(by: string): { key: string; machine: string } | { name: string } {
  const agent = /^updater\/(.+)$/.exec(by);
  if (agent) return { key: "quality:seed.agent", machine: agent[1] };
  return { name: authorName(by) };
}
