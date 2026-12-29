/** A refused map-form call, in words (decision 0111): its reason and what it names. */
import { QualityError } from "../apiCore";
import { t } from "../i18n";
import { failText, whyOf } from "../reason";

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
  "key_repeated",
  "key_required",
  "key_empty",
  "key_check_running",
  "key_not_checked",
  "no_cut",
  "no_silver",
  "bucket_not_layers",
  "bucket_fixed",
  "bucket_not_location",
];

/** A detail the form names in its own words: the key, when governed. */
const detailWord = (d: string) => (d === "key" ? t("quality:mapForm.col.key") : d);

/** The refusal's text: a known reason with its detail, or a generic one. */
export function refusal(err: unknown): string {
  const body =
    err instanceof QualityError
      ? (err.body as { error?: string; detail?: string | string[] } | undefined)
      : undefined;
  const reason = body?.error;
  // Not one of the form's own: said generically, then why in words.
  if (!reason || !KNOWN.includes(reason))
    return `${t("quality:mapForm.refused.other")} ${failText(err)}`;
  const detail = Array.isArray(body.detail)
    ? body.detail.map(detailWord).join("; ")
    : detailWord(body.detail ?? "");
  // Its detail is in the text; the request id follows.
  const id = whyOf(err).requestId;
  const text = t(`quality:mapForm.refused.${reason}`, { detail });
  return id ? `${text} ${t("quality:reason.request", { id })}` : text;
}

/** A dimension's, severity's or type's name, as the form shows it. */
export const named = (kind: "dimension" | "severity" | "silver", name: string) =>
  t(`quality:mapForm.${kind}.${name}`);
