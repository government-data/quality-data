/**
 * Which map form is open, app-wide (decision 0111): a new table's, offered
 * by a toast once its sample is profiled, or a mapped dataset's editor,
 * opened from its properties. `MapFormHost` shows it.
 */
import { createSignal } from "solid-js";

/** A map waiting for its form: the job, the dataset it becomes, and its table. */
export interface NewTable {
  job: string;
  dataset: string;
  source: string;
  table: string;
}

/** What is open: a new table, a mapped dataset, or nothing. */
export type Open = { new: NewTable } | { dataset: string } | undefined;

const [open, setOpen] = createSignal<Open>();
export { open };

export const openNewTable = (t: NewTable) => setOpen({ new: t });
export const openEditor = (dataset: string) => setOpen({ dataset });
export const closeForm = () => setOpen(undefined);
