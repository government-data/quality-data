/**
 * What a failed cut's line says (pure). A files cut's convert step
 * (decision 0114) names the file and its columns in its detail (`file
 * NAME: CODE[ (ITEM)][: COL, COL]`): its reason is said in the files'
 * words, naming them, and that line is not shown again raw. Any other
 * failure keeps the cut's reason and the engine's words.
 */

import { t } from "./i18n";

/** A convert step's detail, read. */
export interface FileFailure {
  file: string;
  code: string;
  item?: string;
  columns: string[];
}

const DETAIL = /^file (.+?): ([a-z_]+)(?: \((.*?)\))?(?:: (.+))?$/;

/** The file, code, item and columns a convert step's detail names, if it is one. */
export function fileFailure(detail: string | null | undefined): FileFailure | undefined {
  const m = detail ? DETAIL.exec(detail) : null;
  if (!m) return undefined;
  return {
    file: m[1],
    code: m[2],
    item: m[3] || undefined,
    columns: m[4] ? m[4].split(", ").filter(Boolean) : [],
  };
}

/**
 * A changed file's change in words (amendment of 2026-12-24): its code with
 * the columns it names and, for a file written another way, what changed.
 */
export function changeSentence(code: string, columns: string[], item?: string | null): string {
  const what = item ? t(`quality:flow.change.items.${item}`, { defaultValue: item }) : "";
  return t(`quality:flow.change.${code}`, {
    defaultValue: code,
    columns: columns.join(", "),
    added: columns.join(", "),
    item: what,
  });
}

/** The files a cut stopped on (`file A: CODE…; file B: CODE…`), if each reads. */
export function heldFiles(detail: string | null | undefined): FileFailure[] | undefined {
  if (!detail) return undefined;
  const parts = detail.split(/; (?=file )/).map(fileFailure);
  return parts.every((p) => p) ? (parts as FileFailure[]) : undefined;
}

/** The keys and values a failed cut's line is written from. */
export interface FailureWords {
  /** The reason's key, with its values. */
  why?: { key: string; values: Record<string, string> };
  /** The engine's words to show under it, if any. */
  detail?: string;
}

/** What to say of a cut that failed at `failedAt` with `error` and `detail`. */
export function failureWords(cut: {
  failed_at?: string | null;
  error?: string | null;
  detail?: string | null;
  reference?: string | null;
}): FailureWords {
  // The day's cut of a dataset its rules read was missing, running or
  // failed (2026-12-25): named, not "the engine ended".
  if (cut.error?.startsWith("reference_cut_") && cut.reference) {
    return {
      why: { key: `quality:cuts.why.${cut.error}_of`, values: { dataset: cut.reference } },
    };
  }
  // A set saying "stop the cut" on changed files (amendment of
  // 2026-12-24): each file and its change, and what to do on the page.
  const held = cut.error === "file_structure_changed" ? heldFiles(cut.detail) : undefined;
  if (held?.length === 1) {
    const [h] = held;
    return {
      why: {
        key: "quality:cuts.why.file_structure_changed",
        values: { file: h.file, change: changeSentence(h.code, h.columns, h.item) },
      },
    };
  }
  if (held && held.length > 1) {
    const files = held
      .map((h) => `${h.file} (${changeSentence(h.code, h.columns, h.item)})`)
      .join("; ");
    return {
      why: {
        key: "quality:cuts.why.file_structure_changed_many",
        values: { count: String(held.length), files },
      },
    };
  }
  const f = cut.failed_at === "convert" ? fileFailure(cut.detail) : undefined;
  if (f && cut.error === f.code) {
    return {
      why: {
        key: `quality:files.why.${f.code}`,
        values: { file: f.file, columns: f.columns.join(", "), item: f.item ?? "" },
      },
    };
  }
  // A lake table whose metadata Trino cannot read (2026-12-24: written by
  // a lake machine whose clock was behind): said so, the engine's words kept.
  const broken = cut.detail ? UNREADABLE.exec(cut.detail) : null;
  if (broken) {
    return {
      why: { key: "quality:cuts.why.table_metadata_broken", values: { table: broken[1] } },
      detail: cut.detail ?? undefined,
    };
  }
  // The same clock refused at write time: Iceberg's "Invalid update
  // timestamp … before last snapshot log entry".
  if (cut.detail && CLOCK_BEHIND.test(cut.detail)) {
    return { why: { key: "quality:cuts.why.lake_clock_behind", values: {} }, detail: cut.detail };
  }
  // A column silver lacks at derive time is no column the source dropped
  // (2026-12-27: a derived field before its table was prepared again).
  if (cut.failed_at === "derive" && cut.error === "column_not_found") {
    return {
      why: { key: "quality:cuts.why.derive_column_missing", values: {} },
      detail: cut.detail ?? undefined,
    };
  }
  return {
    why: cut.error ? { key: `quality:cuts.why.${cut.error}`, values: {} } : undefined,
    detail: cut.failed_at && cut.detail ? cut.detail : undefined,
  };
}

/** Trino's words for a table whose metadata it cannot read. */
const UNREADABLE = /Error processing metadata for table ([\w.-]+?)\.?(?:\s|$)/;

/** Iceberg's words for a commit stamped before the table's last entry. */
const CLOCK_BEHIND = /Invalid update timestamp \d+: before last (?:snapshot|metadata) log entry/;

/** The reason's text: a files key falls back to the cut's, then to the bare code. */
export function failureText(cut: { error?: string | null }, w: FailureWords): string {
  if (!w.why) return "";
  const general = cut.error ? t(`quality:cuts.why.${cut.error}`, { defaultValue: cut.error }) : "";
  return t(w.why.key, { ...w.why.values, defaultValue: general });
}

/** A reason's cause and, apart, what to do about it. */
export interface ReasonParts {
  cause: string;
  todo?: string;
}

/**
 * A reason's text cut in two where its cause ends and what to do begins:
 * the reasons are written «cause; what to do» (or «cause. What to do»).
 * A text with neither is all cause. Pure.
 */
export function splitReason(text: string): ReasonParts {
  const at = text.indexOf("; ");
  const dot = /\.\s+(?=\p{Lu})/u.exec(text);
  const cut = at >= 0 ? { i: at, n: 2 } : dot ? { i: dot.index, n: dot[0].length } : undefined;
  if (!cut) return { cause: capital(text.trim()) };
  const cause = text.slice(0, cut.i).trim();
  const todo = text.slice(cut.i + cut.n).trim();
  if (!cause || !todo) return { cause: capital(text.trim()) };
  return { cause: capital(cause), todo: capital(todo) };
}

/** A sentence's first letter in capital, unless its first word is a name
 *  (`detallado_operaciones`, `v1.2`), which stays as written. */
function capital(s: string): string {
  const word = s.split(/\s/, 1)[0] ?? "";
  if (/[_.\d]/.test(word)) return s;
  return s.charAt(0).toUpperCase() + s.slice(1);
}
