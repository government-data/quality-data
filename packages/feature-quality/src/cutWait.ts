/**
 * What a cut waits for before its chain starts, in the words its
 * notification uses (the bell's `cut.wait.*`): another dataset's cut of
 * the day, its source's listing, gold's install, its data bucket, a new
 * file, the lake's pause. Pure: the dialog formats the times.
 */
import type { CutOut } from "./api";
import { t } from "./i18n";

export type CutWait = NonNullable<CutOut["wait"]>;

const KNOWN = new Set([
  "waits_for_gold",
  "waits_for_listing",
  "waits_for_reference",
  "waits_for_data_bucket",
  "waits_for_file",
  "lake_moving",
]);

/** The bell's code for a wait's reason (a refusal's class or a fire's 425). */
export function waitCode(reason: string): string {
  const code =
    reason === "reference_cut_running"
      ? "waits_for_reference"
      : reason === "source_listing"
        ? "waits_for_listing"
        : reason === "gold_not_installed"
          ? "waits_for_gold"
          : reason;
  return KNOWN.has(code) ? code : "waits_for_reference";
}

/** «Esperando el corte de hoy de asesores», or the reason's own words. */
export function waitWords(w: Pick<CutWait, "reason" | "subject">): string {
  const code = waitCode(w.reason);
  if (code === "waits_for_reference" && w.subject)
    return t("quality:cuts.wait.waits_for_reference_of", { subject: w.subject });
  return t(`quality:cuts.wait.${code}`);
}

/** Since when it waits and, when known, until when it may. */
export function waitWhen(w: CutWait, format: (iso: string) => string): string {
  return w.until
    ? t("quality:cuts.waitUntil", { since: format(w.since), until: format(w.until) })
    : t("quality:cuts.waitSince", { since: format(w.since) });
}
