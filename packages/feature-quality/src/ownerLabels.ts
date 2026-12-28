/**
 * The entity's words for its owners, groups and records (decision 0112),
 * read once from `GET /quality/owners` into the texts' values; the
 * defaults stay when it does not answer.
 */
import { api, done } from "./apiCore";
import { setOwnerLabels, type OwnerLabels } from "./i18n";

let asked: Promise<void> | undefined;

/** Reads the installation's words, once. */
export function loadOwnerLabels(): Promise<void> {
  asked ??= done(api.GET("/quality/owners"))
    .then((out) => setOwnerLabels(out.labels as OwnerLabels))
    .catch(() => undefined);
  return asked;
}
