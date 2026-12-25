/**
 * Why something failed, in words a person can act on (pure, 2026-12-24:
 * a map failed with "No se pudo mapear ventas." and nothing else). A
 * refusal or a failed job carries a reason's code; it is said with its
 * text where quality has one (the shared reasons, the cuts' reasons, the
 * files' refusals), else by the code itself; the server's own words
 * follow when it sent any, and the request's id, which the installation's
 * logs name, for support. Nothing ends in a bare "it could not".
 */

import { exists } from "@knime-orchestador/i18n";
import { QualityError } from "./apiCore";
import { t } from "./i18n";

/** What is known of a failure. */
export interface Reason {
  /** The reason's code (`table_not_listed`, `forbidden`…). */
  code?: string;
  /** The HTTP status of a refused call. */
  status?: number;
  /** The server's or the engine's own words, if it sent any. */
  message?: string;
  /** The request's id (`X-Request-Id`). */
  requestId?: string;
}

/** Where a code's sentence is looked for, in order. */
const PLACES = ["quality:reason.code", "quality:cuts.why", "quality:files.refused"];

const words = (v: unknown): string | undefined => {
  if (typeof v === "string") return v.trim() || undefined;
  if (Array.isArray(v)) {
    const all = v.filter((x): x is string => typeof x === "string" && x.trim() !== "");
    return all.length ? all.join("; ") : undefined;
  }
  return undefined;
};

/** What a thrown error says: a refused call's code, words and request id, or a network failure. */
export function whyOf(e: unknown): Reason {
  if (e instanceof QualityError) {
    const body = (e.body ?? {}) as Record<string, unknown>;
    const code = typeof body.error === "string" ? body.error : undefined;
    const message = words(body.message) ?? words(body.detail);
    const requestId =
      e.requestId ?? (typeof body.request_id === "string" ? body.request_id : undefined);
    return { code, status: e.status, message, requestId };
  }
  // `fetch` refused before any answer: the server or the network is away.
  if (e instanceof TypeError) return { code: "network" };
  if (e instanceof Error) return { message: e.message || undefined };
  return {};
}

/** A sentence starting with a capital letter and ending in a full stop. */
function sentence(s: string): string {
  const trimmed = s.trim();
  if (!trimmed) return trimmed;
  const first = trimmed.charAt(0).toLocaleUpperCase() + trimmed.slice(1);
  return /[.!?…:]$/.test(first) ? first : `${first}.`;
}

/** The sentence of a code, if quality has one. */
export function codeSentence(code: string): string | undefined {
  if (!/^[a-z0-9_]+$/.test(code)) return undefined;
  const key = PLACES.map((p) => `${p}.${code}`).find((k) => exists(k));
  return key ? sentence(t(key)) : undefined;
}

/**
 * The reason in words: its code's sentence (or the code, or the status),
 * the server's words, and the request id.
 */
export function reasonText(r: Reason): string {
  const known = r.code ? codeSentence(r.code) : undefined;
  const why =
    known ??
    (r.code
      ? t("quality:reason.unknown", { code: r.code })
      : r.status
        ? t("quality:reason.status", { status: r.status })
        : r.message
          ? undefined
          : t("quality:reason.unavailable"));
  return [why, supportText(r)].filter(Boolean).join(" ");
}

/** A thrown error's reason, in words. */
export const failText = (e: unknown): string => reasonText(whyOf(e));

/** `lead` (what could not be done) followed by why. */
export const failedTo = (lead: string, e: unknown): string => `${lead} ${failText(e)}`;

/** The server's words and the request id of a failure, to follow a specific text ("" if neither). */
export function supportText(r: Reason): string {
  const parts: string[] = [];
  if (r.message && r.message !== r.code)
    parts.push(t("quality:reason.said", { message: r.message }));
  if (r.requestId) parts.push(t("quality:reason.request", { id: r.requestId }));
  return parts.join(" ");
}

/** `text`, followed by the failure's server words and request id. */
export const withSupport = (text: string, e: unknown): string =>
  [text, supportText(whyOf(e))].filter(Boolean).join(" ");

/**
 * A refusal said with the text `place` keeps for its code (`values` filled
 * in), followed by the server's words and the request id; a code `place`
 * has no text for is said as {@link failText} says it.
 */
export function refusedWith(place: string, e: unknown, values?: Record<string, unknown>): string {
  const code = whyOf(e).code;
  const key = code && /^[a-z0-9_]+$/.test(code) ? `${place}.${code}` : undefined;
  return key && exists(key) ? withSupport(t(key, values), e) : failText(e);
}
