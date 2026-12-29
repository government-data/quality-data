/**
 * A layout's declarative extension (decision 0114, amendment of
 * 2026-12-27) as the API carries it: fixed-width positions and record
 * types, where a column's text comes from, its steps, more date and number
 * forms, a workbook's extra sheets and the control totals. Pure helpers
 * for the layout dialog; the server checks it all again on save.
 */

import type { ColumnType, Item, Layout } from "./filesApi";

export type LineEnd = "any" | "crlf" | "lf";
export type Align = "zeros_left" | "spaces_right" | "spaces_left";
export type Role = "header" | "trailer" | "detail" | "skip";

/** How a record type's lines are told: first or last line, or a slice's value. */
export type When =
  { line: "first" | "last" } | { slice: { start: number; end: number; equals: string } };

export type Step =
  | "trim"
  | "strip_zeros"
  | "remove_spaces"
  | { pad_left: { width: number; char?: string } }
  | { slice: { start: number; end?: number | null } }
  | { concat: { columns: string[]; separator: string } }
  | { split: { separator: string; index: number } }
  | { map: { values: Record<string, string>; default?: string | null } }
  | { constant: { value: string } };

export type StepKind =
  | "trim"
  | "strip_zeros"
  | "remove_spaces"
  | "pad_left"
  | "slice"
  | "concat"
  | "split"
  | "map"
  | "constant";

export const STEP_KINDS: StepKind[] = [
  "trim",
  "strip_zeros",
  "remove_spaces",
  "pad_left",
  "slice",
  "concat",
  "split",
  "map",
  "constant",
];

/** Where a column's text comes from. */
export type ColumnFrom =
  | "field"
  | "part"
  | { column: { name: string } }
  | { file_date: { pattern: string; base_year?: number | null } }
  | { constant: { value: string } }
  | { header: { record: string; field: string } };

export type FromKind = "field" | "part" | "column" | "file_date" | "constant";
export const FROM_KINDS: FromKind[] = ["field", "column", "part", "file_date", "constant"];

export interface Column {
  name: string;
  type: Item<ColumnType>;
  from?: ColumnFrom;
  start?: number;
  end?: number;
  steps?: Step[];
  align?: Align;
}

export interface FixedRecord {
  name: string;
  role: Role;
  when?: When;
  fields?: Column[];
  width?: number;
}

export interface FixedWidthFormat {
  format: "fixed_width";
  line_end: Item<LineEnd>;
  records?: FixedRecord[];
}

export type ControlKind = "count" | "sum" | "distinct" | "sequence";
export const CONTROL_KINDS: ControlKind[] = ["count", "sum", "distinct", "sequence"];

/** What a count control counts: the detail records, or every line that is not blank. */
export type CountOf = "detail" | "lines";
export const COUNT_OF: CountOf[] = ["detail", "lines"];

export interface Control {
  name: string;
  field?: string | null;
  kind: ControlKind;
  column?: string;
  /** Count only; absent: `detail`. */
  of?: CountOf;
}

/** A pattern's `{…}` token, without its braces ("" when none). */
export function tokenOf(pattern: string): string {
  return /\{([^}]*)\}/.exec(pattern)?.[1] ?? "";
}

/** Whether a name pattern's date token has a reduced year (`yy`, `y`, `yyy`). */
export function reducedYear(pattern: string): boolean {
  const runs = tokenOf(pattern).match(/y+/g) ?? [];
  return runs.some((r) => r.length < 4);
}

export { ALL_DATE_FORMATS, shortYear } from "./standardNames";

/** A layout's fixed-width format, if it reads one. */
export function fixedOf(layout: Layout): FixedWidthFormat | undefined {
  const f = layout.format as { format: string };
  return f.format === "fixed_width" ? (layout.format as unknown as FixedWidthFormat) : undefined;
}

/** An item a person set. */
export function confirmed<T>(value: T): Item<T> {
  return { value, origin: "confirmed", by: "", at: "" };
}

/** Where a column's text comes from, by kind. */
export function fromKind(c: Column): FromKind | "header" {
  const f = c.from ?? "field";
  if (typeof f === "string") return f;
  return Object.keys(f)[0] as FromKind | "header";
}

/** A column's source of `kind`, keeping what it can. */
export function fromOf(kind: FromKind, others: string[]): ColumnFrom {
  switch (kind) {
    case "field":
    case "part":
      return kind;
    case "column":
      return { column: { name: others[0] ?? "" } };
    case "file_date":
      return { file_date: { pattern: "*_{yyyyMMdd}.txt" } };
    case "constant":
      return { constant: { value: "" } };
  }
}

/** A step's kind. */
export function stepKind(s: Step): StepKind {
  return typeof s === "string" ? s : (Object.keys(s)[0] as StepKind);
}

/** A new step of `kind`, with plain defaults. */
export function newStep(kind: StepKind): Step {
  switch (kind) {
    case "trim":
    case "strip_zeros":
    case "remove_spaces":
      return kind;
    case "pad_left":
      return { pad_left: { width: 2, char: "0" } };
    case "slice":
      return { slice: { start: 1, end: 1 } };
    case "concat":
      return { concat: { columns: [], separator: "" } };
    case "split":
      return { split: { separator: "-", index: 1 } };
    case "map":
      return { map: { values: {}, default: null } };
    case "constant":
      return { constant: { value: "" } };
  }
}

/** A value map written as `A=uno; B=dos`, read back. */
export function mapText(values: Record<string, string>): string {
  return Object.entries(values)
    .map(([k, v]) => `${k}=${v}`)
    .join("; ");
}

export function readMapText(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const part of text.split(";")) {
    const at = part.indexOf("=");
    if (at <= 0) continue;
    out[part.slice(0, at).trim()] = part.slice(at + 1).trim();
  }
  return out;
}

const FOLD: Record<string, string> = Object.fromEntries(
  [..."áàäâ"]
    .map((c) => [c, "a"])
    .concat(
      [..."éèëê"].map((c) => [c, "e"]),
      [..."íìïî"].map((c) => [c, "i"]),
      [..."óòöô"].map((c) => [c, "o"]),
      [..."úùüû"].map((c) => [c, "u"]),
      [["ñ", "n"]],
    ),
);

/**
 * The Trino name of each column, as the server makes them (lower case,
 * accents and other characters folded to `_`, a leading digit prefixed,
 * repeats numbered).
 */
export function trinoNames(names: string[]): string[] {
  const seen = new Set<string>();
  return names.map((raw, i) => {
    let plain = "";
    for (const ch of raw.trim().toLowerCase()) {
      const folded = FOLD[ch] ?? (/[a-z0-9]/.test(ch) ? ch : "_");
      if (!(folded === "_" && plain.endsWith("_"))) plain += folded;
    }
    let base = plain.replace(/^_+|_+$/g, "");
    if (!base) base = `col_${i + 1}`;
    else if (/^[0-9]/.test(base)) base = `c_${base}`;
    base = base.slice(0, 60);
    let name = base;
    for (let k = 2; seen.has(name); k++) name = `${base}_${k}`;
    seen.add(name);
    return name;
  });
}

/**
 * The table's columns as a cut writes them: the layout's, then each field
 * of a header record as `<record>_<field>`.
 */
export function tableNames(layout: Layout): string[] {
  const cols = (layout.columns as Column[]).map((c) => c.name);
  const header = (fixedOf(layout)?.records ?? [])
    .filter((r) => r.role === "header")
    .flatMap((r) => (r.fields ?? []).map((f) => `${r.name}_${f.name}`));
  return [...cols, ...header];
}

/**
 * The header's and trailer's fields (what a control compares with), each
 * as `<record>.<field>`: a header and a trailer may both have a `total`.
 */
export function metadataFields(layout: Layout): string[] {
  return (fixedOf(layout)?.records ?? [])
    .filter((r) => r.role === "header" || r.role === "trailer")
    .flatMap((r) => (r.fields ?? []).map((f) => `${r.name}.${f.name}`));
}

/** A metadata key as shown: `encabezado.total` → «encabezado · total». */
export function metadataLabel(key: string): string {
  const at = key.indexOf(".");
  return at > 0 ? `${key.slice(0, at)} · ${key.slice(at + 1)}` : key;
}

/** The layout with column `i` replaced by `f(column)`. */
export function withColumn(layout: Layout, i: number, f: (c: Column) => Column): Layout {
  return {
    ...layout,
    columns: (layout.columns as Column[]).map((c, j) => (j === i ? f(c) : c)) as Layout["columns"],
  };
}

/** The layout with a column added after the others. */
export function addColumn(layout: Layout, c: Column): Layout {
  return { ...layout, columns: [...(layout.columns as Column[]), c] as Layout["columns"] };
}

export function removeColumn(layout: Layout, i: number): Layout {
  return {
    ...layout,
    columns: (layout.columns as Column[]).filter((_, j) => j !== i) as Layout["columns"],
  };
}

/** A new text column named `name`, from `from`. */
export function textColumn(name: string, from: ColumnFrom = "field"): Column {
  const c: Column = { name, type: confirmed<ColumnType>({ kind: "text", max_chars: null }) };
  if (from !== "field") c.from = from;
  return c;
}

/** The layout with its fixed-width format replaced by `f(format)`. */
export function withFixed(layout: Layout, f: (x: FixedWidthFormat) => FixedWidthFormat): Layout {
  const x = fixedOf(layout);
  return x ? { ...layout, format: f(x) as unknown as Layout["format"] } : layout;
}

/** The layout's control totals. */
export function controlsOf(layout: Layout): Control[] {
  return ((layout as { checks?: Control[] }).checks ?? []) as Control[];
}

export function withControls(layout: Layout, checks: Control[]): Layout {
  return { ...layout, checks } as Layout;
}

/** A workbook's extra sheets (read as the same table). */
export function alsoSheets(layout: Layout): string[] {
  const f = layout.format as { format: string; also?: string[] };
  return f.format === "sheet" ? (f.also ?? []) : [];
}

export function withAlsoSheets(layout: Layout, also: string[]): Layout {
  const f = layout.format as { format: string };
  return f.format === "sheet"
    ? { ...layout, format: { ...layout.format, also } as Layout["format"] }
    : layout;
}
