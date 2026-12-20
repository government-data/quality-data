/**
 * A mapped dataset's edits (decision 0111, point 3): they accumulate in the
 * page as one change set until "Guardar cambios" sends it. Each edit
 * replaces an earlier one of the same thing; one that undoes another takes
 * both out. Pure: the editor holds it in a signal.
 */
import type { ChangeIn, FieldOut } from "./api";

/** What the change touches: one field, or the table. */
export function subject(c: ChangeIn): string | undefined {
  switch (c.op) {
    case "add_field":
      return c.column;
    case "set_key":
    case "set_dashboard":
      return undefined;
    case "remove_rule":
    case "set_severity":
      return undefined;
    default:
      return c.field;
  }
}

/** Two changes that set the same thing: the later replaces the earlier. */
function same(a: ChangeIn, b: ChangeIn): boolean {
  if (a.op !== b.op) return false;
  switch (a.op) {
    case "set_key":
    case "set_dashboard":
      return true;
    case "describe":
    case "set_roles":
    case "set_type":
    case "set_negatives":
    case "remove_field":
      return subject(a) === subject(b);
    case "set_severity":
      return b.op === "set_severity" && a.file === b.file && a.id === b.id;
    default:
      return false;
  }
}

/** The change that undoes `c`, if one does. */
function undoes(c: ChangeIn, other: ChangeIn): boolean {
  if (c.op === "add_cell" && other.op === "remove_cell")
    return c.field === other.field && c.dimension === other.dimension;
  if (c.op === "remove_cell" && other.op === "add_cell")
    return c.field === other.field && c.dimension === other.dimension;
  return false;
}

/** `all` with `c`: an equal change replaced, an opposite one taken out with it. */
export function withChange(all: ChangeIn[], c: ChangeIn): ChangeIn[] {
  const opposite = all.findIndex((x) => undoes(c, x));
  if (opposite >= 0) return all.filter((_, i) => i !== opposite);
  if (c.op === "remove_field") {
    // A field added here and removed again: nothing of it is sent.
    const added = all.findIndex((x) => x.op === "add_field" && subject(x) === c.field);
    if (added >= 0) return all.filter((x) => subject(x) !== c.field);
    return [...all.filter((x) => subject(x) !== c.field), c];
  }
  const kept = all.filter((x) => !same(x, c));
  return [...kept, c];
}

/** `all` without the changes of `field` (the panel's "Descartar"). */
export function withoutField(all: ChangeIn[], field: string): ChangeIn[] {
  return all.filter((x) => subject(x) !== field);
}

/** A row's badge: a field added, one being removed, one edited, or none. */
export type Badge = "new" | "removed" | "edited" | undefined;

export function badge(all: ChangeIn[], field: string): Badge {
  const mine = all.filter((x) => subject(x) === field);
  if (mine.some((x) => x.op === "add_field")) return "new";
  if (mine.some((x) => x.op === "remove_field")) return "removed";
  return mine.length > 0 ? "edited" : undefined;
}

/** Whether the set touches rules or measures (they may go to a draft). */
export function touchesRules(all: ChangeIn[]): boolean {
  return all.some((x) =>
    [
      "add_rule",
      "remove_rule",
      "set_severity",
      "add_cell",
      "remove_cell",
      "add_field",
      "remove_field",
    ].includes(x.op),
  );
}

/** A mapped field as it looks with the pending changes: what the panel shows. */
export function viewed(f: FieldOut, all: ChangeIn[]): FieldOut {
  let out: FieldOut = { ...f, roles: [...f.roles], measures: [...f.measures], rules: [...f.rules] };
  for (const c of all) {
    if (c.op === "describe" && c.field === f.field) out = { ...out, description: c.text ?? null };
    if (c.op === "set_roles" && c.field === f.field) out = { ...out, roles: c.roles };
    if (c.op === "set_type" && c.field === f.field) out = { ...out, silver: c.silver };
    if (c.op === "set_negatives" && c.field === f.field) out = { ...out, negatives: c.on };
    if (c.op === "add_cell" && c.field === f.field && !out.measures.includes(c.dimension))
      out = { ...out, measures: [...out.measures, c.dimension] };
    if (c.op === "remove_cell" && c.field === f.field)
      out = { ...out, measures: out.measures.filter((d) => d !== c.dimension) };
    if (c.op === "remove_rule")
      out = { ...out, rules: out.rules.filter((r) => !(r.file === c.file && r.id === c.id)) };
    if (c.op === "set_severity")
      out = {
        ...out,
        rules: out.rules.map((r) =>
          r.file === c.file && r.id === c.id ? { ...r, severity: c.severity } : r,
        ),
      };
  }
  return out;
}

/** The suggested validations of `field` the set adds. */
export function addedRules(all: ChangeIn[], field: string): string[] {
  return all.flatMap((x) => (x.op === "add_rule" && x.field === field ? [x.id] : []));
}

/** The key with the pending changes. */
export function keyOf(key: string[], all: ChangeIn[]): string[] {
  const last = [...all].reverse().find((x) => x.op === "set_key");
  return last?.op === "set_key" ? last.fields : key;
}

/** `all` without the changes `drop` names (a suggestion unticked, a removal undone). */
export function without(all: ChangeIn[], drop: (c: ChangeIn) => boolean): ChangeIn[] {
  return all.filter((x) => !drop(x));
}
