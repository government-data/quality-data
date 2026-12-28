/**
 * "Cambios por exportar" (decision 0111, point 6): the datasets from the
 * applied configuration release changed here since, and their export as a
 * `.zip` (the files at their repository paths, `changes.patch`,
 * `export.json`). The configuration's routes are outside the OpenAPI
 * contract (as the releases' own), so these two calls are typed here.
 */
import { sessionExpired } from "@knime-orchestador/feature-kit";
import { QualityError, requestIdOf } from "../apiCore";

/** Where the people's API is, as the typed client's base. */
const BASE = "/quality/api/quality/configuration";

export interface ExportFile {
  file: string;
  path: string;
  change: "added" | "changed" | "removed";
}

export interface ExportDataset {
  dataset: string;
  files: ExportFile[];
  /** Every changed file is on `main` as it was last exported. */
  exported: boolean;
  last_export: { at: string; by: string | null } | null;
  may_export: boolean;
}

/** A source whose `monitoring:` changed here since the release (decision 0115). */
export interface ExportSource {
  source: string;
  files: ExportFile[];
  exported: boolean;
  last_export: { at: string; by: string | null } | null;
  may_export: boolean;
}

export interface ExportChanges {
  /** The applied release they diverge from; none before the first. */
  release: string | null;
  datasets: ExportDataset[];
  /** Absent from a server before sources were exported. */
  sources?: ExportSource[];
}

async function call(path: string): Promise<Response> {
  const r = await fetch(`${BASE}${path}`, { credentials: "include" });
  if (r.status === 401) sessionExpired();
  if (!r.ok)
    throw new QualityError(r.status, await r.json().catch(() => undefined), requestIdOf(r));
  return r;
}

/** The file name the server gave, or one of our own. */
export function fileName(disposition: string | null, fallback: string): string {
  return /filename="([^"]+)"/.exec(disposition ?? "")?.[1] ?? fallback;
}

export const exportApi = {
  changes: async (): Promise<ExportChanges> => (await call("/changes")).json(),
  /** Downloads the export of `datasets` (and of `sources`' monitoring). */
  download: async (datasets: string[], sources: string[] = []): Promise<void> => {
    const q = new URLSearchParams({ datasets: datasets.join(",") });
    if (sources.length) q.set("sources", sources.join(","));
    const r = await call(`/exports?${q}`);
    const url = URL.createObjectURL(await r.blob());
    const name = fileName(r.headers.get("content-disposition"), "configuracion-cambios.zip");
    const a = Object.assign(document.createElement("a"), { href: url, download: name });
    a.click();
    URL.revokeObjectURL(url);
  },
};
