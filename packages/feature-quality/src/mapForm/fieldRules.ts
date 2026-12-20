/**
 * From a mapped field's row to its rules (decision 0111): the address of
 * the rules editor (`/quality/rules/:dataset/:file`) for that field, and
 * which fields have a draft of their rules waiting. Pure: the editor
 * itself is the rules page's, reached by this address.
 */
import { addRuleHref, fieldFile } from "../newRule";
import type { FieldOut } from "./api";

/** The search parameter the rules editor reads to offer "Volver al mapeo". */
export const FROM_MAP = "map";

/**
 * Where the field's rules are edited: its own file (`<Field>.yaml`) when
 * it has one or none of its rules lives elsewhere; else the file of its
 * first rule, opened at it. A field with no rules opens its own file,
 * new, with a first rule ready when the person may write rules.
 */
export function rulesAddress(dataset: string, f: FieldOut, mayWrite: boolean): string {
  const own = fieldFile(f.field);
  const elsewhere = f.rules.find((r) => r.file !== own);
  const inOwn = own !== undefined && f.rules.some((r) => r.file === own);
  const file = inOwn || !elsewhere ? own : elsewhere.file;
  const query = new URLSearchParams({ from: FROM_MAP });
  if (!file) {
    // A field whose name makes no file of its own: the dataset's rules.
    return `/quality/rules?${new URLSearchParams({ dataset })}`;
  }
  if (!inOwn && elsewhere) query.set("rule", elsewhere.id);
  if (f.rules.length === 0 && mayWrite) query.set("add", f.field);
  return `/quality/rules/${encodeURIComponent(dataset)}/${encodeURIComponent(file)}?${query}`;
}

/** A new rule for the field in its own file, unsaved, with the way back to the mapping. */
export const addAddress = (dataset: string, field: string) =>
  addRuleHref(dataset, field, { from: FROM_MAP });

/** An open draft of a dataset's rules, with the one file it changes, if one. */
export interface DraftOfFile {
  id: string;
  author: string;
  file?: string;
}

/** The field's newest draft of its own file, if any (`drafts` newest first). */
export function draftOf(drafts: DraftOfFile[], field: string): DraftOfFile | undefined {
  const own = fieldFile(field);
  return own ? drafts.find((d) => d.file === own) : undefined;
}
