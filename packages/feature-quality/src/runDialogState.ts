import { createSignal } from "solid-js";

/**
 * Which dataset's runs dialog (RunDialog.tsx) is open, and on what tab:
 * apart from the dialog so _Run now_'s toast (runCut.ts) opens it too.
 */

export type RunTab = "cuts" | "schedules";

/** The dialog open: its dataset and tab. */
export const [shown, setShown] = createSignal<{ dataset: string; tab: RunTab }>();

/** Opens a dataset's runs dialog on `tab` (from its menu in the tree, or a toast). */
export const openRun = (dataset: string, tab: RunTab) => setShown({ dataset, tab });

/**
 * The dataset whose runs a link opens (`?runs=<dataset>`, the bell's
 * notifications of a cut, core decision 0113), if the value is a dataset's
 * name.
 */
export function runFromAddress(value: unknown): string | undefined {
  const v = Array.isArray(value) ? value[0] : value;
  return typeof v === "string" && /^[a-z][a-z0-9_]{0,62}$/.test(v) ? v : undefined;
}

/** How often an open cuts list is read again while a cut is under way (ms). */
export const CUTS_REFRESH_MS = 10_000;

/**
 * How often an open cuts list is read again while every cut is done or
 * failed (ms): a cut opened elsewhere (a schedule, another person, the
 * shell's _Run now_) shows without reopening, at a third of the pace.
 */
export const CUTS_IDLE_REFRESH_MS = 30_000;

/**
 * Whether an open cuts list has a cut under way: one still extracting,
 * evaluating or waiting moves on its own (a wait noted after the dialog
 * opened, the step it reached, its end).
 */
export function cutsUnderWay(
  cuts: readonly { state: string; wait?: unknown }[] | undefined,
): boolean {
  return (cuts ?? []).some((c) => c.wait != null || (c.state !== "done" && c.state !== "failed"));
}

/**
 * When an open cuts list is read again: soon while a cut is under way,
 * slower while none is (one may start elsewhere), and not while the page
 * is hidden (it is read again once shown).
 */
export function cutsRefreshMs(
  cuts: readonly { state: string; wait?: unknown }[] | undefined,
  hidden: boolean,
): number | undefined {
  if (hidden) return undefined;
  return cutsUnderWay(cuts) ? CUTS_REFRESH_MS : CUTS_IDLE_REFRESH_MS;
}
