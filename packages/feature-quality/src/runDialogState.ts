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
