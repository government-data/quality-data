/**
 * How unique a chosen key is (decision 0111): the counts the server reads
 * in the engine with silver's own key normalization, and the words the form
 * shows for them. Counts only: no key or value reaches the browser.
 */
import { counted, t } from "../i18n";
import type { KeyCheckAsked, KeyCheckOut, KeyCounts } from "./api";

/** How often a check is asked after while it runs, and for how long. */
export const POLL_MS = 1500;
export const GIVE_UP_MS = 10 * 60 * 1000;

/** What the form says of a key's counts. */
export type KeyVerdict = {
  /** "Con esta clave: N claves repetidas que agrupan M registros de T". */
  summary: string;
  /** "Registros sin clave completa: K", when some. */
  keyless?: string;
  /** The warning, when keys repeat: different entities would merge. */
  warning?: string;
};

const n = (v: number) => v.toLocaleString();

/** The words for `c`. */
export function keyVerdict(c: KeyCounts): KeyVerdict {
  const summary = t("quality:mapForm.keyCheck.summary", {
    repeated: counted("repeatedKeys", c.repeated_keys),
    records: counted("recordsOf", c.repeated_records, { total: n(c.records) }),
  });
  return {
    summary,
    keyless: c.keyless > 0 ? t("quality:mapForm.keyCheck.keyless", { n: n(c.keyless) }) : undefined,
    warning: c.repeated_keys > 0 ? t("quality:mapForm.keyCheck.warning") : undefined,
  };
}

/** Whether two keys are the same, part for part. */
export const sameKey = (a: string[], b: string[]) =>
  a.length === b.length && a.every((x, i) => x === b[i]);

/** The ways to ask and read a check, so tests can fake them. */
export type KeyCheckPorts = {
  ask: (key: string[]) => Promise<KeyCheckAsked>;
  read: (job: string) => Promise<KeyCheckOut>;
  wait: (ms: number) => Promise<void>;
  /** Whether the answer is still wanted (the key did not change meanwhile). */
  wanted: () => boolean;
};

/**
 * Asks a check of `key` and follows it until it is done or failed; `null`
 * when it was no longer wanted or took too long.
 */
export async function followKeyCheck(
  key: string[],
  ports: KeyCheckPorts,
): Promise<KeyCheckOut | null> {
  const asked = await ports.ask(key);
  for (let waited = 0; waited < GIVE_UP_MS; waited += POLL_MS) {
    if (!ports.wanted()) return null;
    const out = await ports.read(asked.job);
    if (out.state === "done" || out.state === "failed") return out;
    await ports.wait(POLL_MS);
  }
  return null;
}
