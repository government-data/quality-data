/**
 * A files source's page (decision 0114, amendment of 2026-12-24): its
 * state in one call (where its files are, its files and the sets taking
 * each, its sets and who maps them), the sets proposed for files no set
 * takes, and what a person does with a set: accept or discard a changed
 * file, rename or delete it, say what a cut does with a changed file and
 * when its datasets are cut (schedule or a file's arrival), and
 * convert a sample of it for its table to be mapped. The core's two calls
 * that mark a lake bucket (Settings → Lake) are here too, for whoever may.
 */

import type { components } from "@knime-orchestador/api-client";
import { api, csrf, done, QualityError } from "./apiCore";

export type Overview = components["schemas"]["Overview"];
export type OverviewFile = components["schemas"]["OverviewFile"];
export type OverviewSet = components["schemas"]["OverviewSet"];
export type FileVerdict = components["schemas"]["FileVerdict"];
export type ProposedSet = components["schemas"]["ProposedOut"];

/** A set, by its series and part. */
export interface SetRef {
  series: string;
  part: string;
}

const at = (source: string, s: SetRef) => ({ path: { source, series: s.series, part: s.part } });

export const setsApi = {
  overview: (source: string) =>
    done(api.GET("/quality/sources/{source}/files/overview", { params: { path: { source } } })),
  proposal: (source: string) =>
    done(api.GET("/quality/sources/{source}/sets/proposal", { params: { path: { source } } })),
  /** Checks the files no set's verdict covers yet against their sets. */
  check: (source: string) =>
    done(
      api.POST("/quality/sources/{source}/files/check", {
        params: { path: { source } },
        headers: csrf(),
      }),
    ),
  accept: (source: string, s: SetRef, name: string) =>
    done(
      api.POST("/quality/sources/{source}/sets/{series}/{part}/accept", {
        params: at(source, s),
        body: { name },
        headers: csrf(),
      }),
    ),
  discard: (source: string, s: SetRef, name: string) =>
    done(
      api.POST("/quality/sources/{source}/sets/{series}/{part}/discard", {
        params: at(source, s),
        body: { name },
        headers: csrf(),
      }),
    ),
  onChange: (source: string, s: SetRef, onChange: "skip" | "stop") =>
    done(
      api.PUT("/quality/sources/{source}/sets/{series}/{part}/on-change", {
        params: at(source, s),
        body: { on_change: onChange },
        headers: csrf(),
      }),
    ),
  /** When the set's datasets are cut: on their schedules or as a file arrives. */
  onArrival: (source: string, s: SetRef, onArrival: "schedule" | "arrival") =>
    done(
      api.PUT("/quality/sources/{source}/sets/{series}/{part}/on-arrival", {
        params: at(source, s),
        body: { on_arrival: onArrival },
        headers: csrf(),
      }),
    ),
  rename: (source: string, s: SetRef, to: string) =>
    done(
      api.POST("/quality/sources/{source}/sets/{series}/{part}/rename", {
        params: at(source, s),
        body: { to },
        headers: csrf(),
      }),
    ),
  remove: (source: string, s: SetRef) =>
    done(
      api.DELETE("/quality/sources/{source}/sets/{series}/{part}", {
        params: at(source, s),
        headers: csrf(),
      }),
    ),
  /** Converts the set's newest readable file, for its table to be profiled. */
  sample: (source: string, s: SetRef) =>
    done(
      api.POST("/quality/sources/{source}/sets/{series}/{part}/sample", {
        params: at(source, s),
        headers: csrf(),
      }),
    ),
};

/** The core's call (Settings → Lake): a refusal as a {@link QualityError}. */
async function core(path: string, body?: unknown): Promise<void> {
  const res = await fetch(`/api${path}`, {
    method: "POST",
    credentials: "include",
    headers: { ...csrf(), ...(body ? { "content-type": "application/json" } : {}) },
    body: body ? JSON.stringify(body) : undefined,
  });
  if (!res.ok) throw new QualityError(res.status, await res.json().catch(() => undefined));
}

export const lakeMarks = {
  /** Whether the core has `bucket` marked for layers (Settings → Lake's list, for who may read it). */
  marked: async (bucket: string): Promise<boolean> => {
    const res = await fetch("/api/lake/data-buckets", { credentials: "include" });
    if (!res.ok) return false;
    const body = (await res.json().catch(() => undefined)) as
      { buckets?: { bucket: string; layers?: boolean }[] } | undefined;
    return !!body?.buckets?.some((b) => b.bucket === bucket && b.layers);
  },
  /** The bucket marked as a data bucket (it exists already: a source reads it). */
  dataBucket: (bucket: string) => core("/lake/data-buckets", { bucket, create: false }),
  /** The data bucket marked for layers. */
  layers: (bucket: string) => core(`/lake/data-buckets/${encodeURIComponent(bucket)}/layers`),
};

/** A refusal's datasets (`set_in_use`), if the API sent them. */
export function datasetsOf(e: unknown): string[] {
  const b = e instanceof QualityError ? (e.body as { datasets?: unknown } | undefined) : undefined;
  return Array.isArray(b?.datasets) ? b.datasets.filter((d) => typeof d === "string") : [];
}

/** A refusal's reason (`cannot_accept`), if the API sent one. */
export function reasonOf(e: unknown): string | undefined {
  return e instanceof QualityError
    ? (e.body as { reason?: string } | undefined)?.reason
    : undefined;
}
