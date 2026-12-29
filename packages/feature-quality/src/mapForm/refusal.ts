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

/** The body of a refusal naming an owners' field the directory does not register. */
interface NotRegistered {
  field?: string;
  registered?: string[];
}

/**
 * An owners' field the directory does not register as an owner code's field
 * (`owners_field_not_registered`, here and at the table's properties): the
 * field and the registered names, or that none is registered.
 */
export function notRegistered(body: NotRegistered): string {
  const registered = body.registered ?? [];
  return registered.length === 0
    ? t("quality:mapForm.refused.owners_field_not_registered_none")
    : t("quality:mapForm.refused.owners_field_not_registered", {
        field: body.field ?? "",
        registered: registered.join(", "),
      });
}

/** A detail the form names in its own words: the key, when governed. */
const detailWord = (d: string) => (d === "key" ? t("quality:mapForm.col.key") : d);

/** The refusal's text: a known reason with its detail, or a generic one. */
export function refusal(err: unknown): string {
  const body =
    err instanceof QualityError
      ? (err.body as { error?: string; detail?: string | string[] } | undefined)
      : undefined;
  const reason = body?.error;
  const id = whyOf(err).requestId;
  const withId = (text: string) => (id ? `${text} ${t("quality:reason.request", { id })}` : text);
  if (reason === "owners_field_not_registered") return withId(notRegistered(body as NotRegistered));
  // Not one of the form's own: said generically, then why in words.
  if (!reason || !KNOWN.includes(reason))
    return `${t("quality:mapForm.refused.other")} ${failText(err)}`;
  const detail = Array.isArray(body.detail)
    ? body.detail.map(detailWord).join("; ")
    : detailWord(body.detail ?? "");
  // Its detail is in the text; the request id follows.
  return withId(t(`quality:mapForm.refused.${reason}`, { detail }));
}

/** A dimension's, severity's or type's name, as the form shows it. */
export const named = (kind: "dimension" | "severity" | "silver", name: string) =>
  t(`quality:mapForm.${kind}.${name}`);
