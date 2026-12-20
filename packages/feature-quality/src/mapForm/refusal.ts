/** A refused map-form call, in words (decision 0111): its reason and what it names. */
import { QualityError } from "../apiCore";
import { t } from "../i18n";

const KNOWN = [
  "not_sampled",
  "published",
  "dataset_exists",
  "no_column",
  "unknown_name",
  "no_validation",
  "no_column_mapped",
  "owners_link",
  "no_owners_directory",
  "write",
  "lint",
  "stale",
  "governed",
  "type_locked",
  "field_in_use",
  "rules_use_field",
  "forbidden",
  "nothing_to_export",
];

/** The refusal's text: a known reason with its detail, or a generic one. */
export function refusal(err: unknown): string {
  const body =
    err instanceof QualityError
      ? (err.body as { error?: string; detail?: string | string[] } | undefined)
      : undefined;
  const reason = body?.error;
  if (!reason || !KNOWN.includes(reason)) return t("quality:mapForm.refused.other");
  const detail = Array.isArray(body.detail) ? body.detail.join("; ") : (body.detail ?? "");
  return t(`quality:mapForm.refused.${reason}`, { detail });
}

/** A dimension's, severity's or type's name, as the form shows it. */
export const named = (kind: "dimension" | "severity" | "silver", name: string) =>
  t(`quality:mapForm.${kind}.${name}`);
