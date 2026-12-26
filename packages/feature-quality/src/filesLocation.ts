/**
 * Where a files source's raw files are (decision 0114, amendment of
 * 2026-12-22): quality's landing (uploads), a data bucket of the lake, or
 * an S3-compatible store read with the source's own access key. The form's
 * fields per place, the API's answers as texts, pure; and the calls.
 */

import type { components } from "@knime-orchestador/api-client";
import { formatDateTime, formatNumber } from "@knime-orchestador/i18n";
import { api, csrf, done, QualityError } from "./apiCore";
import { counted, t } from "./i18n";
import { failText, withSupport } from "./reason";

export type Probe = components["schemas"]["Probe"];
export type Listing = components["schemas"]["Listing"];
export type ListingOut = components["schemas"]["ListingOut"];
export type LastListing = components["schemas"]["LastListing"];

export const PLACES = ["landing", "lake", "s3"] as const;
export type Place = (typeof PLACES)[number];

/** The location's own field keys (the driver's others are its own). */
export const LOCATION_KEYS = [
  "location",
  "bucket",
  "prefix",
  "endpoint",
  "region",
  "ca",
  "access_key",
  "secret_key",
];

/** The fields each place writes, in the form's order. */
const BY_PLACE: Record<Place, string[]> = {
  landing: [],
  lake: ["bucket", "prefix"],
  s3: ["endpoint", "region", "bucket", "prefix", "ca", "access_key", "secret_key"],
};

/** The place `values` say (left out: the landing). */
export function placeOf(values: Record<string, string>): Place {
  const v = values.location;
  return v === "lake" || v === "s3" ? v : "landing";
}

/** The location fields `place` shows. */
export function placeFields(place: Place): string[] {
  return BY_PLACE[place];
}

/**
 * The values with the place switched to `place`: the other places' fields
 * left out (a bucket chosen for the lake is not an S3 store's), the
 * landing written as no location at all.
 */
export function withPlace(values: Record<string, string>, place: Place): Record<string, string> {
  const kept: Record<string, string> = {};
  for (const [k, v] of Object.entries(values)) {
    if (!LOCATION_KEYS.includes(k) || BY_PLACE[place].includes(k)) kept[k] = v;
  }
  if (place !== "landing") kept.location = place;
  return kept;
}

/** The location fields a place needs that are still empty (secrets kept count as set). */
export function placeMissing(values: Record<string, string>, stored: string[]): string[] {
  const place = placeOf(values);
  const needed =
    place === "lake"
      ? ["bucket"]
      : place === "s3"
        ? ["endpoint", "bucket", "access_key", "secret_key"]
        : [];
  return needed.filter((k) => !(values[k] ?? "").trim() && !stored.includes(k));
}

/** The location refusals with a text of their own. */
const LOCATION_CODES = [
  "location_denied",
  "location_not_found",
  "location_unreachable",
  "location_tls",
  "not_a_data_bucket",
  "location_invalid",
  "location_unavailable",
];

/** A location refusal's code, from an API error. */
export function failureOf(e: unknown): string {
  const code =
    e instanceof QualityError ? (e.body as { error?: string } | undefined)?.error : undefined;
  return code ?? "other";
}

/** A location refusal as the person reads it. */
export function failureText(code: string): string {
  return t(`quality:sources.location.failure.${LOCATION_CODES.includes(code) ? code : "other"}`);
}

/**
 * A thrown location refusal as the person reads it: its known text, or
 * the generic one followed by the reason in words; then the server's
 * words and the request id.
 */
export function failureTextOf(e: unknown): string {
  const code = failureOf(e);
  const text = failureText(code);
  return LOCATION_CODES.includes(code) ? withSupport(text, e) : `${text} ${failText(e)}`;
}

/** The form's values as a test sends them: secrets apart, empty ones left out, fields trimmed. */
export function testedValues(values: Record<string, string>): {
  fields: Record<string, string>;
  secrets: Record<string, string>;
} {
  const fields: Record<string, string> = {};
  const secrets: Record<string, string> = {};
  for (const [k, v] of Object.entries(values)) {
    if (!v.trim()) continue;
    if (k === "access_key" || k === "secret_key") secrets[k] = v;
    else fields[k] = v.trim();
  }
  return { fields, secrets };
}

/** What a test found, said. */
export function probeText(p: Probe, prefix = ""): string {
  if (p.objects === 0 && p.folders === 0)
    return t("quality:sources.location.reachedEmpty", { prefix: prefix || "/" });
  return t("quality:sources.location.reached", {
    objects: counted("files", p.objects),
    folders: counted("folders", p.folders),
    more: p.more ? t("quality:sources.location.more") : "",
  });
}

/** Where a listed source reads from, said (`undefined` for the landing). */
export function whereText(l: ListingOut): string | undefined {
  if (!l.bucket || l.location === "landing") return undefined;
  const where =
    t(`quality:files.bucket.${l.location === "s3" ? "s3" : "lake"}`, { bucket: l.bucket }) +
    (l.prefix ? t("quality:files.bucket.prefix", { prefix: l.prefix }) : "");
  return t("quality:files.bucket.readsFrom", { where });
}

const count = (c: Record<string, unknown>, k: string) =>
  typeof c[k] === "number" ? (c[k] as number) : 0;

/** Why a listing leaves an object out, as its texts name them. */
const SKIP_REASONS = ["name", "depth", "format"] as const;

/** How many folders under its prefix a location is read to (the server's `MAX_DEPTH`). */
export const MAX_DEPTH = 5;

/** The newest listing's skipped objects, one line per reason. */
export function skippedLines(skipped: LastListing["skipped"], total: number): string[] {
  const lines: string[] = [];
  for (const reason of SKIP_REASONS) {
    const names = skipped.filter((s) => (s.reason || "name") === reason).map((s) => s.name);
    if (names.length)
      lines.push(
        t(`quality:files.bucket.skipped.${reason}`, { names: names.join(", "), max: MAX_DEPTH }),
      );
  }
  const left = total - skipped.length;
  if (left > 0) lines.push(t("quality:files.bucket.skipped.more", { n: left }));
  return lines;
}

/** The newest listing's lines: what it found, or why it failed; an empty prefix says to check it. */
export function lastLines(
  last: LastListing | null | undefined,
  where?: { bucket?: string | null; prefix?: string | null },
): string[] {
  if (!last) return [t("quality:files.bucket.never")];
  const at = formatDateTime(last.listed_at);
  if (last.error) {
    return [
      t("quality:files.bucket.lastFailed", { at, why: failureText(codeOfError(last.error)) }),
    ];
  }
  const c = (last.counts ?? {}) as Record<string, unknown>;
  const lines = [
    t("quality:files.bucket.last", {
      at,
      new: counted("listedNew", count(c, "new")),
      changed: counted("listedChanged", count(c, "changed")),
      gone: counted("listedGone", count(c, "gone")),
      back: counted("listedBack", count(c, "back")),
      unchanged: counted("listedUnchanged", count(c, "unchanged")),
    }),
  ];
  const gone = Array.isArray(c.gone_names) ? (c.gone_names as string[]) : [];
  if (gone.length) lines.push(t("quality:files.bucket.goneNames", { names: gone.join(", ") }));
  lines.push(...skippedLines(last.skipped, Math.max(count(c, "skipped"), last.skipped.length)));
  const folders = count(c, "folders");
  if (folders)
    lines.push(t("quality:files.bucket.folders", { n: formatNumber(folders), count: folders }));
  const read = ["new", "changed", "back", "unchanged"].reduce((n, k) => n + count(c, k), 0);
  if (read === 0 && last.skipped.length === 0 && where?.bucket)
    lines.push(
      t(where.prefix ? "quality:files.bucket.emptyPrefix" : "quality:files.bucket.emptyBucket", {
        bucket: where.bucket,
        prefix: where.prefix ?? "",
      }),
    );
  return lines;
}

/** A listing's stored error as one of the failure codes (by the words the store answered). */
export function codeOfError(error: string): string {
  const e = error.toLowerCase();
  if (/accessdenied|forbidden|403|signature|invalidaccesskeyid/.test(e)) return "location_denied";
  if (/nosuchbucket|404|not found/.test(e)) return "location_not_found";
  if (/certificate|tls|ssl/.test(e)) return "location_tls";
  return "location_unreachable";
}

export const locationApi = {
  dataBuckets: async () => (await done(api.GET("/quality/data-buckets"))).buckets,
  test: (source: string, fields: Record<string, string>, secrets: Record<string, string>) =>
    done(
      api.POST("/quality/sources/{source}/files/test", {
        params: { path: { source } },
        body: { fields, secrets },
        headers: csrf(),
      }),
    ),
  listNow: (source: string) =>
    done(
      api.POST("/quality/sources/{source}/files/list", {
        params: { path: { source } },
        headers: csrf(),
      }),
    ),
  listing: (source: string) =>
    done(api.GET("/quality/sources/{source}/files/listing", { params: { path: { source } } })),
};
