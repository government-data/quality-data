import { createSignal } from "solid-js";

/**
 * Toast notifications every feature shares: the outcome of an action, an
 * error, a notice. One store for the app; the shell mounts the `Toaster`
 * (Toast.tsx) once, outside the pages, so a toast stays in sight from any
 * section.
 */

export type ToastKind = "success" | "error" | "info" | "warning";

/** What a toast offers to do next (open what the action started, do it another way). */
export interface ToastAction {
  label: string;
  run: () => void;
}

export interface Toast {
  id: number;
  kind: ToastKind;
  title: string;
  body?: string;
  action?: ToastAction;
}

const [toasts, setToasts] = createSignal<Toast[]>([]);
let nextId = 1;
const MAX_VISIBLE = 5;

/** The toasts in sight, oldest first. */
export { toasts };

export function dismiss(id: number) {
  setToasts((all) => all.filter((x) => x.id !== id));
}

/**
 * Shows a toast; its id, for `dismiss` once what it says is over.
 * `ms`: how long it stays (5 s by default; errors, 9 s); `null` keeps it
 * until the person closes it (or it is dismissed). `action`: a button on
 * it, which closes the toast and runs.
 */
export function toast(
  kind: ToastKind,
  title: string,
  body?: string,
  ms?: number | null,
  action?: ToastAction,
): number {
  // The same one in sight already: once is enough.
  const same = toasts().find((x) => x.kind === kind && x.title === title && x.body === body);
  if (same) return same.id;
  const id = nextId++;
  setToasts((all) => [...all, { id, kind, title, body, action }].slice(-MAX_VISIBLE));
  if (ms !== null) setTimeout(() => dismiss(id), ms ?? (kind === "error" ? 9000 : 5000));
  return id;
}

/** Runs a toast's action: the toast goes, then what it offered happens. */
export function act(x: Toast) {
  dismiss(x.id);
  x.action?.run();
}
