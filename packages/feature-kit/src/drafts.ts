/**
 * Form drafts: what the person typed and has not saved, kept by the core
 * (`/api/drafts/{key}`, 24 hours) so it survives the session's end — the
 * shell sends the page to sign in, and every value in memory is gone.
 *
 * This file holds what decides (the key, what is never kept, whether to
 * save) and the keeper that talks to the core; `useDraft` ties it to a Solid
 * form. No timer but the debounce of a burst of edits; no polling.
 *
 * Mirrored in the quality module's feature-kit (same file): keep both alike.
 */

/** How long after the last edit a draft is saved. */
export const DRAFT_SAVE_DELAY_MS = 2000;

/** The core's longest form key. */
export const DRAFT_KEY_MAX = 200;

/** Field names never kept, at any depth: secrets of every kind. */
export const SECRET_NAME =
  /pass(word|wd|phrase)?$|password|secret|token|api[_-]?key|credential|private[_-]?key/i;

/** The characters a key part keeps as they are; any other is `~XX`. */
const PLAIN = /[A-Za-z0-9._-]/;

/** One part of a key: other characters as `~XX` (their UTF-8 bytes). */
export function draftKeyPart(raw: string): string {
  let out = "";
  for (const ch of raw) {
    if (PLAIN.test(ch)) {
      out += ch;
      continue;
    }
    for (const byte of new TextEncoder().encode(ch)) {
      out += `~${byte.toString(16).toUpperCase().padStart(2, "0")}`;
    }
  }
  return out;
}

/** A short, stable digest of `text` (FNV-1a, 32 bits), for long keys. */
function digest(text: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16).padStart(8, "0");
}

/**
 * The form's key: its route (`/quality/datasets` → `quality.datasets`), the
 * form's id and, when it edits one, the entity's id, joined by `:`. A key
 * past {@link DRAFT_KEY_MAX} keeps its start and a digest of the whole.
 */
export function buildDraftKey(route: string, formId: string, entityId?: string): string {
  const path = route
    .split(/[?#]/)[0]!
    .split("/")
    .filter((p) => p !== "")
    .map(draftKeyPart)
    .join(".");
  const parts = [path || "root", draftKeyPart(formId)];
  if (entityId !== undefined && entityId !== "") parts.push(draftKeyPart(entityId));
  const key = parts.join(":");
  if (key.length <= DRAFT_KEY_MAX) return key;
  return `${key.slice(0, DRAFT_KEY_MAX - 11)}~h${digest(key)}`;
}

/** The DOM fields marked as never kept, by their `name` (or `data-draft-name`). */
export const EXCLUDED_SELECTOR = [
  'input[type="password"]',
  "[data-draft-exclude]",
  "[data-personal]",
  'input[autocomplete="current-password"]',
  'input[autocomplete="new-password"]',
  'input[autocomplete="one-time-code"]',
].join(",");

/** The names of the fields under `root` that must never be kept. */
export function excludedNames(root: ParentNode | null | undefined): Set<string> {
  const names = new Set<string>();
  if (!root) return names;
  root.querySelectorAll(EXCLUDED_SELECTOR).forEach((el) => {
    const name = el.getAttribute("data-draft-name") ?? el.getAttribute("name");
    if (name) names.add(name);
  });
  return names;
}

const isPlainObject = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

/**
 * The form's values to keep: without the names in `exclude` (a top-level
 * name, or a dotted path such as `credentials.password`) and without any
 * field whose name looks like a secret ({@link SECRET_NAME}), at any depth.
 */
export function draftValues(
  values: Record<string, unknown>,
  exclude: Iterable<string> = [],
): Record<string, unknown> {
  const out = new Set(exclude);
  const strip = (value: unknown, path: string): unknown => {
    if (Array.isArray(value)) return value.map((v) => strip(v, path));
    if (!isPlainObject(value)) return value;
    const kept: Record<string, unknown> = {};
    for (const [name, v] of Object.entries(value)) {
      const at = path ? `${path}.${name}` : name;
      if (out.has(at) || out.has(name) || SECRET_NAME.test(name)) continue;
      if (typeof v === "function" || v === undefined) continue;
      kept[name] = strip(v, at);
    }
    return kept;
  };
  return strip(values, "") as Record<string, unknown>;
}

/** `value` as JSON with every object's keys sorted (the core may reorder them). */
export function stableJson(value: unknown): string {
  const sort = (v: unknown): unknown => {
    if (Array.isArray(v)) return v.map(sort);
    if (!isPlainObject(v)) return v;
    return Object.fromEntries(
      Object.keys(v)
        .sort()
        .map((k) => [k, sort(v[k])]),
    );
  };
  return JSON.stringify(sort(value)) ?? "";
}

/** What to do with the draft after an edit. */
export type DraftAction = "save" | "delete" | "none";

/**
 * The form's kept values now (`current`), as loaded (`baseline`) and as last
 * saved (`saved`, none yet: undefined), each serialised: save a changed
 * form, delete a draft of a form back as loaded, else nothing.
 */
export function draftAction(
  current: string,
  baseline: string,
  saved: string | undefined,
): DraftAction {
  if (current === baseline) return saved === undefined ? "none" : "delete";
  return current === saved ? "none" : "save";
}
