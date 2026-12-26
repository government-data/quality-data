/**
 * The confirmation dialog's decisions, apart from Solid so they are tested
 * in Node: when the action may go, where the focus starts, where Tab goes
 * inside a dialog, and the texts shown while it runs or after it failed.
 */

/** How the action reads: `danger` for what cannot be undone. */
export type ConfirmTone = "normal" | "danger";

/**
 * Whether the confirm button may be pressed: not while the action runs,
 * and, when a name must be typed, only once it is typed exactly (spaces
 * around it forgiven, nothing else).
 */
export function confirmReady(opts: {
  pending?: boolean;
  typeToConfirm?: string;
  typed?: string;
}): boolean {
  if (opts.pending) return false;
  if (opts.typeToConfirm === undefined || opts.typeToConfirm === "") return true;
  return (opts.typed ?? "").trim() === opts.typeToConfirm;
}

/**
 * The control that takes the focus when the dialog opens: the name's field
 * when one must be typed; else cancel for a dangerous action (Enter right
 * after opening must not destroy anything), confirm for a normal one.
 */
export function initialFocus(opts: {
  tone: ConfirmTone;
  typeToConfirm?: string;
}): "typed" | "cancel" | "confirm" {
  if (opts.typeToConfirm) return "typed";
  return opts.tone === "danger" ? "cancel" : "confirm";
}

/**
 * Where Tab (or Shift+Tab) sends the focus inside a dialog so it never
 * leaves it: from the last control to the first and back, and into the
 * dialog when the focus is outside it or on the dialog itself. `undefined`:
 * the browser's own move stays inside, nothing to do.
 */
export function trapTab<T>(
  focusables: readonly T[],
  active: T | null,
  shift: boolean,
): T | undefined {
  if (focusables.length === 0) return undefined;
  const first = focusables[0];
  const last = focusables[focusables.length - 1];
  const at = active === null ? -1 : focusables.indexOf(active);
  if (at < 0) return shift ? last : first;
  if (shift && at === 0) return last;
  if (!shift && at === focusables.length - 1) return first;
  return undefined;
}

/** The selector of what may take the focus inside a dialog. */
export const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]):not([type="hidden"]), ' +
  'select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

/** What a failed action says inside the dialog. */
export function failureText(err: unknown, fallback: string): string {
  if (err instanceof Error && err.message.trim() !== "") return err.message;
  if (typeof err === "string" && err.trim() !== "") return err;
  if (err && typeof err === "object") {
    const o = err as { message?: unknown; error?: unknown };
    if (typeof o.message === "string" && o.message.trim() !== "") return o.message;
    if (typeof o.error === "string" && o.error.trim() !== "") return o.error;
  }
  return fallback;
}
