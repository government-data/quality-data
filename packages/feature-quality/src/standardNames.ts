/**
 * Encodings and date forms by their standards' names (amendment of
 * 2026-12-27): IANA charset names and `DateTimeFormatter` patterns, as the
 * server writes them; a layout saved before still says the earlier names
 * (`windows1252`, `dmy`…), read here as the standard ones. The texts are
 * keyed by the earlier names. Pure.
 */

/** Each encoding's standard name and its text's key. */
const ENCODING_KEYS: Readonly<Record<string, string>> = {
  "UTF-8": "utf8",
  "UTF-16LE": "utf16_le",
  "UTF-16BE": "utf16_be",
  "windows-1252": "windows1252",
  "ISO-8859-1": "latin1",
};

/** Each date form's pattern and its text's key. */
const DATE_KEYS: Readonly<Record<string, string>> = {
  "dd/MM/yyyy": "dmy",
  "yyyy-MM-dd": "iso",
  yyyyMMdd: "compact",
  ddMMyyyy: "dmy_compact",
  "MM/dd/yyyy": "mdy",
  "dd/MM/yy": "dmy_short",
  ddMMyy: "dmy_compact_short",
  yyMMdd: "compact_short",
};

const byKey = (m: Readonly<Record<string, string>>) =>
  Object.fromEntries(Object.entries(m).map(([name, key]) => [key, name]));
/** Earlier names that are no encoding of their own now: UTF-8 with its
 * byte order mark is UTF-8 (the mark is read and left out). */
const ENCODING_NAMES: Readonly<Record<string, string>> = {
  ...byKey(ENCODING_KEYS),
  utf8_bom: "UTF-8",
  "UTF-8-BOM": "UTF-8",
};
const DATE_NAMES = byKey(DATE_KEYS);

/** The encodings, by standard name. */
export const ENCODINGS = Object.keys(ENCODING_KEYS);

/** Every date form, by pattern (detection guesses the first three). */
export const ALL_DATE_FORMATS = Object.keys(DATE_KEYS);

/** An encoding's standard name (an earlier name read as it). */
export function standardEncoding(v: string): string {
  return ENCODING_NAMES[v] ?? v;
}

/** An encoding's text key. */
export function encodingKey(v: string): string {
  return ENCODING_KEYS[standardEncoding(v)] ?? v;
}

/** A date form's pattern (an earlier name read as it). */
export function standardDate(f: string): string {
  return DATE_NAMES[f] ?? f;
}

/** A date form's text key. */
export function dateKey(f: string): string {
  return DATE_KEYS[standardDate(f)] ?? f;
}

/** Whether a form writes the year in two digits (it needs a pivot). */
export function shortYear(f: string): boolean {
  const p = standardDate(f);
  return p.includes("yy") && !p.includes("yyyy");
}
