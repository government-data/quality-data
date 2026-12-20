/**
 * The person's choice of a column's dimensions (the user, 2026-12-19:
 * "elegir o eliminar dimensiones al momento de mapear"): remove any, add
 * any the catalog offers for the column (`addable`, the server's), with
 * the validations each brings. Pure: the forms hold the state.
 */
import type { components } from "@knime-orchestador/api-client";
import type { ValidationOut } from "./api";

export type AddableOut = components["schemas"]["AddableOut"];

/** The picker's value of an option: the dimension, with validity's kind. */
export const optionValue = (a: { dimension: string; kind?: string | null }) =>
  a.kind ? `${a.dimension}:${a.kind}` : a.dimension;

/** The option a picker value names. */
export const optionOf = (all: AddableOut[], value: string) =>
  all.find((a) => optionValue(a) === value);

/** What the picker offers: every dimension not shown as a chip, those that cannot be added included (with their reason). */
export const pickable = (all: AddableOut[], chips: string[]) =>
  all.filter((a) => !chips.includes(a.dimension));

/** `all` with each validation once, the first kept. */
export function unique(all: ValidationOut[]): ValidationOut[] {
  const seen = new Set<string>();
  return all.filter((v) => (seen.has(v.id) ? false : (seen.add(v.id), true)));
}

/**
 * The validation ids that go with `dimension` going: those of that
 * dimension no other dimension still on brings.
 */
export function goingWith(
  dimension: string,
  on: string[],
  offered: ValidationOut[],
  addable: AddableOut[],
): string[] {
  const kept = new Set(
    addable
      .filter((a) => a.dimension !== dimension && on.includes(a.dimension))
      .flatMap((a) => a.validations.map((v) => v.id)),
  );
  for (const v of offered)
    if (v.dimension !== dimension && on.includes(v.dimension)) kept.add(v.id);
  return offered.filter((v) => v.dimension === dimension && !kept.has(v.id)).map((v) => v.id);
}

type ChangeIn = components["schemas"]["ChangeIn"];
type FieldOut = components["schemas"]["FieldOut"];

/** A mapped field's edit: the changes to add and those to take out. */
export interface FieldEdit {
  add: ChangeIn[];
  drop: (c: ChangeIn) => boolean;
}

/** The validations `dimension` brings to a mapped field: the suggested ones, else the option's. */
function brought(f: FieldOut, dimension: string, a?: AddableOut): ValidationOut[] {
  const suggested = f.suggestions.validations.filter((v) => v.dimension === dimension);
  return suggested.length > 0 ? suggested : (a?.validations ?? []);
}

/** The map's own rules of the field under `dimension` (`MAP-<Field>-…`, one field each). */
const mapRules = (f: FieldOut, dimension: string) =>
  f.rules.filter((r) => r.from_map && r.dimension === dimension);

/**
 * Dimension `a` on for a mapped field: its cell, its map rules back if
 * this set removed them, the validations it brings that the field lacks.
 */
export function addOnField(f: FieldOut, a: AddableOut): FieldEdit {
  const own = mapRules(f, a.dimension);
  const has = new Set(f.rules.map((r) => r.id));
  const cell: ChangeIn = {
    op: "add_cell",
    field: f.field,
    dimension: a.dimension,
    kind: a.dimension === "validity" ? (a.kind ?? null) : null,
  };
  const rules: ChangeIn[] = brought(f, a.dimension, a)
    .filter((v) => !has.has(v.id))
    .map((v) => ({ op: "add_rule", field: f.field, id: v.id }));
  return {
    add: [cell, ...rules],
    drop: (c) => c.op === "remove_rule" && own.some((r) => r.file === c.file && r.id === c.id),
  };
}

/**
 * `dimension` off for a mapped field: its cell, the map's own rules of
 * that dimension, and any of its validations this set was adding.
 */
export function removeOnField(f: FieldOut, dimension: string): FieldEdit {
  const going = new Set([
    ...brought(f, dimension).map((v) => v.id),
    ...f.addable
      .filter((a) => a.dimension === dimension)
      .flatMap((a) => a.validations.map((v) => v.id)),
  ]);
  const cell: ChangeIn = { op: "remove_cell", field: f.field, dimension };
  const rules: ChangeIn[] = mapRules(f, dimension).map((r) => ({
    op: "remove_rule",
    file: r.file,
    id: r.id,
  }));
  return {
    add: [cell, ...rules],
    drop: (c) => c.op === "add_rule" && c.field === f.field && going.has(c.id),
  };
}

/** Validity's kind a pending change of the field chose, if any. */
export function pendingKind(changes: ChangeIn[], field: string): string | null {
  const c = changes.find(
    (x) => x.op === "add_cell" && x.field === field && x.dimension === "validity",
  );
  return c?.op === "add_cell" ? (c.kind ?? null) : null;
}

/** The validations the field's pending cells bring (beyond its suggestions), for the panel to list. */
export function pendingValidations(f: FieldOut, changes: ChangeIn[]): ValidationOut[] {
  const cells = changes.flatMap((x) => (x.op === "add_cell" && x.field === f.field ? [x] : []));
  const fromOptions = cells.flatMap((c) => {
    const a = f.addable.find(
      (o) =>
        o.dimension === c.dimension && (c.dimension !== "validity" || !c.kind || o.kind === c.kind),
    );
    return a?.validations ?? [];
  });
  const has = new Set(f.rules.map((r) => r.id));
  return unique([...f.suggestions.validations, ...fromOptions]).filter((v) => !has.has(v.id));
}
