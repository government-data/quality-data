/**
 * A files source (decision 0114): its landed files, its parts' layouts
 * (guessed from a file, confirmed and saved by a person) and the files a
 * cut read. The layout is edited here as the API carries it; the helpers
 * are pure.
 */

import type { components } from "@knime-orchestador/api-client";
import { api, csrf, done, QualityError, requestIdOf } from "./apiCore";
import type { Column, Control, FixedWidthFormat } from "./layoutModel";

export type LandedFile = components["schemas"]["LandedFile"];
export type SavedLayout = components["schemas"]["Saved"];
export type CutFile = components["schemas"]["CutFile"];
export type Suggestion = components["schemas"]["Suggestion"];

/** An item of a layout: its value, detected (with a confidence) or confirmed. */
export interface Item<T> {
  value: T;
  origin: "detected" | "confirmed";
  confidence?: number;
  by?: string;
  at?: string;
}

export type ColumnType =
  | { kind: "integer" }
  | {
      kind: "decimal";
      point: string;
      grouping: string | null;
      scale: number;
      /** The decimals written without a mark (`0001250` is 12,50). */
      implied?: boolean;
      /** The sign after the digits (`125-`). */
      trailing_sign?: boolean;
      /** A rate written ×100 (`12,50` is 0,1250). */
      percent?: boolean;
    }
  | {
      kind: "date";
      format: string;
      /** Other forms tried in order. */
      also?: string[];
      /** Two-digit years below it are 20yy, the others 19yy. */
      pivot?: number | null;
    }
  | { kind: "text"; max_chars: number | null };

export type TypeKind = ColumnType["kind"];

/** Delimited text: its separator and quote. */
export interface DelimitedFormat {
  format: "delimited";
  separator: Item<string | null>;
  quote: Item<string | null>;
}

/** A workbook's sheet (xlsx, xls, ods): which sheet, the row its table starts at (1-based). */
export interface SheetFormat {
  format: "sheet";
  sheet: Item<string>;
  first_row: Item<number>;
  /** Other sheets read as the same table (their name as a column, if asked). */
  also?: string[];
}

export interface Layout {
  format: DelimitedFormat | SheetFormat | FixedWidthFormat;
  encoding: Item<string>;
  header: Item<boolean>;
  columns: Column[];
  checks?: Control[];
}

/**
 * A guess: the series its name suggests, the layout, each column's Trino
 * name, and notes before confirming it (`no_separator`, `fixed_width`).
 */
export interface Detected {
  suggestion: Suggestion;
  layout: Layout;
  columns: string[];
  notes: string[];
  /** A workbook's sheets and their rows (empty for text). */
  sheets?: { name: string; rows: number }[];
}

/** What a layout makes of a file's first bytes (the preview). */
export interface Preview {
  columns: string[];
  rows: string[][];
  rejects: { line: number; column: string | null; reason: string; text: string }[];
  loaded: number;
  rejected: number;
  metadata: Record<string, string>;
  metadata_errors: Record<string, string>;
  controls: {
    name: string;
    kind: string;
    field?: string | null;
    expected?: string | null;
    found: string;
    ok: boolean;
  }[];
  partial: boolean;
  masked: boolean;
}

/** What a person already set, for the file to be read again with it. */
export interface Hints {
  encoding?: string;
  /** One character; `""`: one field per line. */
  separator?: string;
  header?: boolean;
  /** A workbook's sheet to read. */
  sheet?: string;
  /** A workbook's row the table starts at (1-based); guessed when absent. */
  first_row?: number;
  /** Read as fixed width (positions declared after). */
  fixed_width?: boolean;
}

/** A layout's workbook format, if it reads a sheet. */
export function sheetOf(layout: Layout): SheetFormat | undefined {
  return layout.format.format === "sheet" ? layout.format : undefined;
}

/** The hints a layout gives with its header switched to `header`. */
export function hintsFor(layout: Layout, header: boolean): Hints {
  const sheet = sheetOf(layout);
  if (sheet) return { sheet: sheet.sheet.value, first_row: sheet.first_row.value, header };
  const f = layout.format as DelimitedFormat;
  return { encoding: layout.encoding.value, separator: f.separator.value ?? "", header };
}

/**
 * The hints to read a workbook again on `sheet` from `firstRow` (guessed
 * when absent), its header guessed again.
 */
export function sheetHints(sheet: string, firstRow?: number): Hints {
  return firstRow === undefined ? { sheet } : { sheet, first_row: firstRow };
}

/**
 * The layout read again with `hints` (the header switched): its columns as
 * the server named and typed them; what the person set stays confirmed.
 */
export function reread(before: Layout, again: Layout): Layout {
  if (again.format.format === "sheet") return rereadSheet(before, again, again.format);
  if (again.format.format !== "delimited" || before.format.format !== "delimited") return again;
  const f = before.format;
  return {
    ...again,
    encoding: set(before.encoding.value),
    format: { ...again.format, separator: set(f.separator.value) },
    header: set(again.header.value),
  };
}

/**
 * A workbook read again: the sheet asked for is confirmed, the first row
 * stays confirmed when the person had set it, the header as switched.
 */
function rereadSheet(before: Layout, again: Layout, f: SheetFormat): Layout {
  const had = sheetOf(before);
  const kept = had?.first_row.origin === "confirmed" && had.first_row.value === f.first_row.value;
  return {
    ...again,
    format: {
      ...f,
      sheet: set(f.sheet.value),
      first_row: kept ? set(f.first_row.value) : f.first_row,
    },
    header: set(again.header.value),
  };
}

/**
 * A workbook read again on another sheet or from another first row: the
 * sheet confirmed, the first row confirmed when the person set it, the
 * header as guessed.
 */
export function rereadOn(again: Layout, firstRowSet: boolean): Layout {
  const f = sheetOf(again);
  if (!f) return again;
  return {
    ...again,
    format: {
      ...f,
      sheet: set(f.sheet.value),
      first_row: firstRowSet ? set(f.first_row.value) : f.first_row,
    },
  };
}

/**
 * Whether a guess may be saved as it is: a file read with no separator
 * (one column per line, or fixed width) only once the person says it has
 * a single column.
 */
export function mayConfirm(notes: string[], oneColumn: boolean): boolean {
  return !notes.includes("no_separator") || oneColumn;
}

/** A file's name as the server keeps it (Unicode NFC: `á` one character). */
export function landedName(name: string): string {
  return name.normalize("NFC");
}

export const ENCODINGS = [
  "utf8",
  "utf8_bom",
  "utf16_le",
  "utf16_be",
  "windows1252",
  "latin1",
] as const;
export const TYPE_KINDS: TypeKind[] = ["integer", "decimal", "date", "text"];
export const DATE_FORMATS = ["dmy", "iso", "compact"] as const;

/** An item a person set: no longer a guess (the server writes who and when on save). */
function set<T>(value: T): Item<T> {
  return { value, origin: "confirmed", by: "", at: "" };
}

/** A column's type of `kind`, keeping what the old type said when it can. */
export function typeOf(kind: TypeKind, old: ColumnType): ColumnType {
  if (kind === old.kind) return old;
  switch (kind) {
    case "integer":
      return { kind };
    case "decimal":
      return { kind, point: ",", grouping: null, scale: 2 };
    case "date":
      return { kind, format: "dmy" };
    case "text":
      return { kind, max_chars: null };
  }
}

/** The layout with column `i`'s type changed. */
export function withType(layout: Layout, i: number, ty: ColumnType): Layout {
  return {
    ...layout,
    columns: layout.columns.map((c, j) => (j === i ? { ...c, type: set(ty) } : c)),
  };
}

/** The layout with its separator, encoding or header changed. */
export function withSeparator(layout: Layout, separator: string): Layout {
  const f = layout.format;
  if (f.format !== "delimited") return layout;
  const value = separator === "\\t" ? "\t" : separator.slice(0, 1) || null;
  return { ...layout, format: { ...f, separator: set(value) } };
}

export function withEncoding(layout: Layout, encoding: string): Layout {
  return { ...layout, encoding: set(encoding) };
}

export function withHeader(layout: Layout, header: boolean): Layout {
  return { ...layout, header: set(header) };
}

/**
 * Below this a detected item asks to be looked at: a column type some
 * sample values do not read as (they become rejects) is at most 79 %
 * (quality-files' `MIXED_CONFIDENCE`).
 */
export const LOW_CONFIDENCE = 80;

/** How an item came: `detected` with its confidence, or `confirmed`. */
export function originOf(item: Item<unknown>): { origin: Item<unknown>["origin"]; n?: number } {
  return item.origin === "detected"
    ? { origin: "detected", n: item.confidence ?? 0 }
    : { origin: "confirmed" };
}

/** The separator as a person reads it (a tab as `\t`). */
export function shownSeparator(s: string | null): string {
  return s === "\t" ? "\\t" : (s ?? "");
}

/** Whether `name` may be a folder, series or part (Trino's schemas and tables). */
export function validName(name: string): boolean {
  return /^[a-z][a-z0-9_]{0,62}$/.test(name);
}

/**
 * Who landed a file or saved a layout, as the dialog says it: the
 * person's e-mail (never the account's id), a service account by its
 * owner's, unknown when the platform's accounts could not say, or the
 * bucket's listing for a file found where the source reads in place.
 */
export function byWhom(
  email: string | null | undefined,
  serviceAccount?: string | null,
  origin?: string | null,
): { key: "byPerson" | "byServiceAccount" | "byUnknown" | "byListing"; who: string } {
  if (origin === "listed") return { key: "byListing", who: "" };
  if (!email) return { key: "byUnknown", who: "" };
  return { key: serviceAccount ? "byServiceAccount" : "byPerson", who: email };
}

/** A file's size, in KiB or MiB. */
export function sizeOf(bytes: number): string {
  return bytes >= 1 << 20
    ? `${(bytes / (1 << 20)).toFixed(1)} MiB`
    : `${Math.max(1, Math.round(bytes / 1024))} KiB`;
}

const enc = encodeURIComponent;

export const filesApi = {
  list: (source: string) =>
    done(api.GET("/quality/sources/{source}/files", { params: { path: { source } } })),
  layouts: (source: string) =>
    done(api.GET("/quality/sources/{source}/layouts", { params: { path: { source } } })),
  detect: async (source: string, folder: string, name: string, hints: Hints = {}) =>
    (await done(
      api.POST("/quality/sources/{source}/layouts/detect", {
        params: { path: { source } },
        body: { folder, name, ...hints },
        headers: csrf(),
      }),
    )) as unknown as Detected,
  save: (
    source: string,
    series: string,
    part: string,
    body: { folder: string; pattern: string; layout: Layout; detected_from?: string },
  ) =>
    done(
      api.PUT("/quality/sources/{source}/layouts/{series}/{part}", {
        params: { path: { source, series, part } },
        body: { ...body, layout: body.layout as unknown as Record<string, never> },
        headers: csrf(),
      }),
    ),
  preview: async (source: string, folder: string, name: string, layout: Layout) =>
    (await done(
      api.POST("/quality/sources/{source}/layouts/preview", {
        params: { path: { source } },
        body: { folder, name, layout: layout as unknown as Record<string, never> },
        headers: csrf(),
      }),
    )) as unknown as Preview,
  cutFiles: (dataset: string, cut: string) =>
    done(
      api.GET("/quality/datasets/{dataset}/cuts/{cut}/files", {
        params: { path: { dataset, cut } },
      }),
    ),
  /** Lands `file` in `folder`; `replace`: over other content under its name. */
  land: async (source: string, folder: string, file: File, replace: boolean) => {
    const res = await fetch(
      `/quality/api/quality/sources/${enc(source)}/files/${enc(folder)}/${enc(landedName(file.name))}?replace=${replace}`,
      {
        method: "PUT",
        credentials: "include",
        headers: { ...csrf(), "content-type": "application/octet-stream" },
        body: file,
      },
    );
    const body: unknown = await res.json().catch(() => undefined);
    if (!res.ok) throw new QualityError(res.status, body, requestIdOf(res));
    return body as components["schemas"]["LandedOut"];
  },
};

/** A refusal's code, if the API sent one. */
export function refusalOf(e: unknown): string | undefined {
  return e instanceof QualityError ? (e.body as { error?: string } | undefined)?.error : undefined;
}

/** A refusal's format (`file_format_not_supported`: `xlsx`, `parquet`…), if the API sent one. */
export function formatOf(e: unknown): string | undefined {
  return e instanceof QualityError
    ? (e.body as { format?: string } | undefined)?.format
    : undefined;
}

/** The formats a refusal says are read (`csv`, `xlsx`…), if the API sent them. */
export function acceptedOf(e: unknown): string[] | undefined {
  return e instanceof QualityError
    ? (e.body as { accepted?: string[] } | undefined)?.accepted
    : undefined;
}

/** Formats as a person reads them: `CSV, TSV, TXT, XLSX, XLS, ODS`. */
export function acceptedText(accepted: string[] | undefined): string {
  return (accepted?.length ? accepted : ["csv", "tsv", "txt", "xlsx", "xls", "ods"])
    .map((f) => f.toUpperCase())
    .join(", ");
}

/** A files source whose listing is done with no table: no series has its layout confirmed yet. */
export function filesWithoutTables(
  driver: string | undefined,
  listing: { state: string; tables: unknown[] } | undefined,
): boolean {
  return driver === "files" && listing?.state === "listed" && listing.tables.length === 0;
}

const DATE_TOKENS: Record<string, string> = {
  "{yyyy-mm-dd}": "\\d{4}-\\d{2}-\\d{2}",
  "{yyyymmdd}": "\\d{8}",
  "{yyyy-mm}": "\\d{4}-\\d{2}",
};

/**
 * Whether a series' name pattern takes `name` (as the server's
 * `NamePattern`: `*` any text, a date token its digits, the rest
 * literal); no pattern: every file of its folder.
 */
export function patternTakes(pattern: string | null | undefined, name: string): boolean {
  if (!pattern) return true;
  const parts = pattern.split(/(\{yyyy-mm-dd\}|\{yyyymmdd\}|\{yyyy-mm\}|\*)/);
  const re = parts
    .map((p) => (p === "*" ? ".*" : (DATE_TOKENS[p] ?? p.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&"))))
    .join("");
  return new RegExp(`^${re}$`, "u").test(name);
}

/** Whether a saved layout of the file's folder reads it (else it has no series yet). */
export function inSomeSeries(
  file: { folder: string; name: string },
  layouts: SavedLayout[],
): boolean {
  return layouts.some((l) => l.folder === file.folder && patternTakes(l.pattern, file.name));
}

/**
 * The current files no saved layout reads yet, by folder and name: the
 * ones whose layout is to confirm before their series is a table.
 */
export function filesToConfirm<F extends { folder: string; name: string; state: string }>(
  files: F[],
  layouts: SavedLayout[],
): F[] {
  return files
    .filter((f) => f.state === "current" && !inSomeSeries(f, layouts))
    .sort((a, b) => a.folder.localeCompare(b.folder) || a.name.localeCompare(b.name));
}
