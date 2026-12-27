/**
 * The derived fields' form (decision 0114, amendment of 2026-12-27, ruling
 * 7): rows as the person edits them, the body a save or a check sends, and
 * the `derived:` block as the mapping writes it (for «Ver código»). Pure.
 */
import type { components } from "@knime-orchestador/api-client";

type S = components["schemas"];
export type DerivedRead = S["DerivedRead"];
export type DerivedChecked = S["DerivedChecked"];
export type FieldCheck = S["FieldCheck"];
export type DerivedBody = S["DerivedBody"];

/** The types a derived field may have in silver. */
export const DERIVED_TYPES = ["text", "number", "date", "boolean"] as const;
export type DerivedType = (typeof DERIVED_TYPES)[number];

/** One row of the form; `id` only tells rows apart while editing. */
export interface DerivedRow {
  id: number;
  name: string;
  type: DerivedType;
  expr: string;
  description: string;
}

let nextId = 1;

/** A new, empty row. */
export const emptyRow = (): DerivedRow => ({
  id: nextId++,
  name: "",
  type: "text",
  expr: "",
  description: "",
});

/** The rows of what the server read. */
export function rowsOf(read: DerivedRead): DerivedRow[] {
  return read.fields.map((f) => ({
    id: nextId++,
    name: f.name,
    type: (DERIVED_TYPES as readonly string[]).includes(f.type) ? (f.type as DerivedType) : "text",
    expr: f.expr,
    description: f.description ?? "",
  }));
}

/** The body of `rows`: names trimmed; an empty description left out. */
export function bodyOf(rows: DerivedRow[]): DerivedBody {
  const fields: DerivedBody["fields"] = {};
  for (const r of rows) {
    const description = r.description.trim();
    fields[r.name.trim()] = {
      expr: r.expr,
      type: r.type,
      ...(description ? { description } : {}),
    };
  }
  return { fields };
}

/** Names written twice (as a save would keep only the last). */
export function repeated(rows: DerivedRow[]): Set<string> {
  const seen = new Set<string>();
  const twice = new Set<string>();
  for (const r of rows) {
    const n = r.name.trim();
    if (seen.has(n)) twice.add(n);
    seen.add(n);
  }
  return twice;
}

/** Whether `rows` say the same as what was read. */
export function sameAs(rows: DerivedRow[], read: DerivedRead): boolean {
  return JSON.stringify(bodyOf(rows)) === JSON.stringify(bodyOf(rowsOf(read)));
}

const quoted = (s: string) => JSON.stringify(s);

/** The mapping's `derived:` block for `rows`, as the server writes it. */
export function blockOf(rows: DerivedRow[]): string {
  if (rows.length === 0) return "";
  const sorted = [...rows].sort((a, b) =>
    a.name.trim() < b.name.trim() ? -1 : a.name.trim() > b.name.trim() ? 1 : 0,
  );
  const lines = ["derived:"];
  for (const r of sorted) {
    const parts = [`expr: ${quoted(r.expr)}`, `type: ${r.type}`];
    if (r.description.trim()) parts.push(`description: ${quoted(r.description.trim())}`);
    lines.push(`  ${quoted(r.name.trim())}: { ${parts.join(", ")} }`);
  }
  return lines.join("\n");
}

/** The check of the row named `name`, if any. */
export const checkOf = (checked: DerivedChecked | undefined, name: string) =>
  checked?.fields.find((f) => f.name === name.trim());
