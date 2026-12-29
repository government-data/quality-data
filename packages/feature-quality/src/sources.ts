/**
 * What the sources' page computes (decision 0036), pure: a form's values as
 * the API's body, split by the driver into fields and secrets (a secret left
 * empty is left out, so the stored one is kept), and the API's refusals as
 * the texts a person reads.
 */

import {
  noCatalog,
  QualityError,
  type Driver,
  type FilesSourceDeleted,
  type ListingView,
  type Refusal,
  type SourceBody,
  type SourceTable,
  type SourceView,
} from "./api";
import { LOCATION_KEYS } from "./filesLocation";
import { t } from "./i18n";

/** What a mapping may call a source. */
const NAME = /^[a-z][a-z0-9_]{0,62}$/;

export function validName(name: string): boolean {
  return NAME.test(name);
}

/** The body for `driver` from the form's `values`, by field key. */
export function sourceBody(driver: Driver, values: Record<string, string>): SourceBody {
  const fields: Record<string, string> = {};
  const secrets: Record<string, string> = {};
  for (const f of driver.fields) {
    const value = (values[f.key] ?? "").trim();
    if (!value) continue;
    if (f.kind === "secret") secrets[f.key] = values[f.key] ?? "";
    else fields[f.key] = value;
  }
  return { driver: driver.id, fields, secrets };
}

/**
 * The form's values a draft may keep (`useDraft`): every field of `driver`
 * but its credentials (kind `secret`: user and password alike), and nothing
 * of a field the driver does not have.
 */
export function draftFields(
  driver: Driver | undefined,
  values: Record<string, string>,
): Record<string, string> {
  const kept: Record<string, string> = {};
  for (const f of driver?.fields ?? []) {
    if (f.kind !== "secret" && values[f.key] !== undefined) kept[f.key] = values[f.key]!;
  }
  return kept;
}

/** The required fields still empty; a secret already set does not count. */
export function missing(driver: Driver, values: Record<string, string>, set: string[]): string[] {
  return driver.fields
    .filter((f) => f.required && !(values[f.key] ?? "").trim())
    .filter((f) => !(f.kind === "secret" && set.includes(f.key)))
    .map((f) => f.key);
}

/** A field's label in the person's language. */
export function fieldLabel(key: string): string {
  const known = [
    "host",
    "port",
    "database",
    "service",
    "user",
    "password",
    "options",
    "owner",
    "trust_server_certificate",
    "description",
    "retention_days",
    ...LOCATION_KEYS,
  ];
  return known.includes(key) ? t(`quality:sources.field.${key}`) : key;
}

/** A field's hint in the person's language, if it has one. */
export function fieldHint(key: string): string | undefined {
  const known = ["owner", "trust_server_certificate", "description", "prefix", "endpoint", "ca"];
  return known.includes(key) ? t(`quality:sources.fieldHint.${key}`) : undefined;
}

/**
 * Fields the API takes but the driver's list does not show: a files
 * source's `retention_days` is taken and ignored (decision 0114, amended
 * 2026-12-22: quality never deletes raw files by age; a bucket's lifecycle
 * does), and its location, which has a form of its own (`FilesLocation`).
 * A stored retention still goes back on save.
 */
const HIDDEN = ["retention_days", ...LOCATION_KEYS];

/** The fields of `driver` the form shows. */
export function shownFields(driver: Driver): Driver["fields"] {
  return driver.fields.filter((f) => !HIDDEN.includes(f.key));
}

/**
 * A driver as the engine select names it: the product and who reads it for
 * a server ("SQL Server · Lectura con Trino"), what it is for the files
 * landed in the platform; an unknown driver by its id and engine.
 */
export function driverLabel(driver: Driver): string {
  if (driver.id === "files") return t("quality:sources.driverName.files");
  const known = ["postgres", "mysql", "sqlserver", "oracle"];
  const name = known.includes(driver.id) ? t(`quality:sources.driverName.${driver.id}`) : driver.id;
  return `${name} · ${t(`quality:sources.engine.${driver.engine}`)}`;
}

/** A refusal of the API as a text. */
export function refusalText(r: Refusal): string {
  const field = r.field ? fieldLabel(r.field) : "";
  const known = [
    "name",
    "unknown_driver",
    "unknown_field",
    "wrong_place",
    "missing",
    "port",
    "value",
  ];
  const code = known.includes(r.code) ? r.code : "other";
  return t(`quality:sources.refusal.${code}`, { field });
}

/** A listed table as a map names it (decision 0042). */
export function tableRef(table: SourceTable): string {
  return `${table.schema}.${table.name}`;
}

/** The tables whose `schema.name` holds every word of `query`, any case. */
export function filterTables(tables: SourceTable[], query: string): SourceTable[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return tables;
  return tables.filter((table) => {
    const ref = tableRef(table).toLowerCase();
    return words.every((w) => ref.includes(w));
  });
}

/** Whether a listing is on its way: queued, running or retrying. */
export const onItsWay = (l: ListingView | undefined) =>
  l?.state === "listing" || l?.state === "retrying";

/** The source that already names a server another one was saved on (decision 0108). */
export interface ServerTaken {
  source: string;
  server: string;
}

/**
 * Why a source was not saved: its reasons, or one line (a files source of
 * that name still being deleted, decision 0114; its server already linked
 * in another source, decision 0108, with that source to open).
 */
export function saveRefusal(err: unknown): {
  refusals?: Refusal[];
  text?: string;
  taken?: ServerTaken;
} {
  const body =
    err instanceof QualityError
      ? (err.body as { errors?: Refusal[]; error?: string; source?: string; server?: string })
      : undefined;
  if (body?.errors) return { refusals: body.errors };
  if (body?.error === "source_deleting") return { text: t("quality:sources.stillDeleting") };
  if (body?.error === "source_host_taken" && body.source && body.server) {
    const taken = { source: body.source, server: body.server };
    return { text: t("quality:sources.hostTaken", taken), taken };
  }
  return { text: t("quality:common.saveError") };
}

/**
 * What a deleted source's notice says: a files source's lake objects
 * removed, or still being removed by the server (decision 0114).
 */
export function deletedText(name: string, out: FilesSourceDeleted | undefined): string {
  if (!out) return t("quality:sources.deleted", { name });
  return out.lake.lake === "done"
    ? t("quality:sources.filesDeleted", { name, count: out.lake.objects_removed })
    : t("quality:sources.filesDeletedPending", { name, count: out.lake.objects_removed });
}

/** Why a deletion was refused, in the person's words. */
export function deleteRefusal(err: unknown): string {
  if (!(err instanceof QualityError)) return t("quality:common.saveError");
  if (err.status === 422) return t("quality:sources.confirmRefused");
  if (err.status === 409) {
    const datasets = (err.body as { datasets?: string[] } | undefined)?.datasets ?? [];
    return t("quality:sources.inUse", { datasets: datasets.join(", ") });
  }
  if (err.status === 403) return t("quality:common.forbidden");
  if (noCatalog(err)) return t("quality:common.noCatalog");
  if (err.status === 503) return t("quality:common.catalogUnavailable");
  return t("quality:common.saveError");
}

/** What a source's engine said, as the list gives it (a warning, never a refusal). */
export type EngineView = Pick<SourceView, "name" | "driver" | "engine" | "same_engine_as">;

/**
 * The warning for a source that reaches the engine another source already
 * reaches through another address or port; none when it shares it with no
 * source the person may see. A SQL Server source adds the other databases
 * of its server (decision 0108): those of the first other source.
 */
export function sameEngineText(s: EngineView, short = false): string | undefined {
  const others = s.same_engine_as ?? [];
  const first = others[0];
  if (!first) return undefined;
  const quoted = others.map((name) => t("quality:sources.quotedName", { name })).join(", ");
  // PostgreSQL: the same database, on its server or on a replica of it.
  const pg = s.driver === "postgres";
  if (short)
    return t(`quality:sources.${pg ? "sameEngineShortPostgres" : "sameEngineShort"}`, {
      others: quoted,
    });
  const key =
    s.driver === "sqlserver" ? "sameEngineDatabases" : pg ? "sameEnginePostgres" : "sameEngine";
  return t(`quality:sources.${key}`, {
    source: s.name,
    others: quoted,
    engine: s.engine ?? "",
    first,
  });
}
