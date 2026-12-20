import { QualityError, type DeleteMode, type DeletionOut } from "./api";

/** The refusals a dataset's deletion may answer, with the names they carry. */
const KNOWN = [
  "running",
  "referenced",
  "campaign_active",
  "confirm",
  "forbidden",
  "not_found",
  "not_kept",
  "dataset_exists",
];

/** A refusal's text key and the names it lists (datasets or campaigns), if any. */
export function deleteRefusal(err: unknown): { key: string; names: string } {
  const body =
    err instanceof QualityError
      ? (err.body as { error?: string; names?: string[] } | undefined)
      : undefined;
  const word = body?.error;
  return {
    key:
      word && KNOWN.includes(word)
        ? `quality:delete.refused.${word}`
        : "quality:delete.refused.other",
    names: (body?.names ?? []).join(", "),
  };
}

/** Whether `mode` may be sent: _for good_ only with the name typed again. */
export function mayDelete(mode: DeleteMode, dataset: string, typed: string): boolean {
  return mode === "keep" || typed === dataset;
}

/** Whether a deletion still has work under way (its gold rows not gone yet). */
export function removing(d: DeletionOut | undefined): boolean {
  return d?.mode === "all" && d.state === "removing";
}

/** Whether a deletion kept what a restore writes back. */
export function restorable(d: DeletionOut | undefined): boolean {
  return d?.mode === "keep" && d.state === "kept";
}
