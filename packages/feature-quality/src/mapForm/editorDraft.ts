/**
 * The mapped dataset's form's change set: the ways to change it, and its
 * draft kept across the session's end (`useDraft`).
 */
import { buildDraftKey, useDraft } from "@knime-orchestador/feature-kit";
import type { ChangeIn, MapFormOut } from "./api";
import { withChange, without } from "./changeSet";

/** The ways to change the change set. */
export function editsOf(setChanges: (f: (all: ChangeIn[]) => ChangeIn[]) => void) {
  return {
    change: (c: ChangeIn) => setChanges((all) => withChange(all, c)),
    drop: (m: (c: ChangeIn) => boolean) => setChanges((all) => without(all, m)),
    replace: (was: ChangeIn, next: ChangeIn) =>
      setChanges((all) => all.map((c) => (c === was ? next : c))),
  };
}

/** The change set not saved yet survives the session's end (`useDraft`). */
export function editorDraft(
  dataset: () => string,
  form: () => MapFormOut | undefined,
  changes: () => ChangeIn[],
  setChanges: (c: ChangeIn[]) => void,
  setEditing: (on: boolean) => void,
) {
  return useDraft(
    () => buildDraftKey("/quality/map", "edit", dataset()),
    () => ({ changes: changes(), commit: form()?.commit ?? "" }),
    {
      ready: () => !!form(),
      restore: (kept) => {
        if (!Array.isArray(kept.changes)) return;
        setChanges(kept.changes as ChangeIn[]);
        setEditing(true);
      },
    },
  );
}
