/**
 * A source's quality dashboard (decision 0116): an opt-in check kept in the
 * source's document on `main`; the BI module keeps «Calidad · <fuente>» for
 * every source with it on, and tells quality which ones it holds, so each
 * reads off, being made, ready, failed or being removed.
 */

import { createSignal } from "solid-js";
import type { components } from "@knime-orchestador/api-client";
import { api, csrf, done } from "./apiCore";
import { sourceDashboard } from "./biLink";

export type SourceDashboardView = components["schemas"]["SourceDashboardView"];
export type SourceDashboardItem = components["schemas"]["SourceDashboardItem"];
export type SourceDashboardState = SourceDashboardView["state"];

const at = (source: string) => ({ params: { path: { source } } });

export const sourceDashboardApi = {
  view: (source: string) => done(api.GET("/quality/sources/{source}/dashboard", at(source))),
  save: (source: string, shown: boolean) =>
    done(
      api.PUT("/quality/sources/{source}/dashboard", {
        ...at(source),
        body: { shown },
        headers: csrf(),
      }),
    ),
  /** The sources with it on that the person may see, each with its state. */
  list: () => done(api.GET("/quality/source-dashboards")),
};

/** How long the list is kept: a dashboard made meanwhile shows within it. */
const KEEP_MS = 60_000;
/** The list, asked again after a change or once it is older than {@link KEEP_MS}. */
let kept: Promise<SourceDashboardItem[]> | undefined;
let keptAt = 0;
const [changed, setChanged] = createSignal(1);
/** Bumped when a check changed here: whoever reads the list asks again. */
export { changed as sourceDashboardsChanged };

export function sourceDashboards(): Promise<SourceDashboardItem[]> {
  if (!kept || Date.now() - keptAt > KEEP_MS) {
    keptAt = Date.now();
    kept = sourceDashboardApi.list().then((l) => l.sources);
    kept.catch(() => (kept = undefined));
  }
  return kept;
}

/** Forgets the list (a check changed, or a dashboard on its way). */
export function forgetSourceDashboards() {
  kept = undefined;
  setChanged((n) => n + 1);
}

/**
 * The source whose dashboard opens for `dataset` (mapped from `source`):
 * only when BI holds it (`ready`) and the person may view that dataset's
 * results, which is who BI lets open it; none otherwise.
 */
export function boardFor(
  list: SourceDashboardItem[] | undefined,
  source: string | undefined,
  dataset: string,
): string | undefined {
  if (!list || !source) return undefined;
  const s = list.find((x) => x.source === source);
  return s && s.state === "ready" && s.datasets.includes(dataset) ? s.source : undefined;
}

/**
 * The address «Tablero» opens for a dataset: its source's dashboard in the
 * BI module's frame (`app`, the module's id: none when the person may not
 * open BI), on that dataset; none when it is not to be offered.
 */
export function boardLink(
  list: SourceDashboardItem[] | undefined,
  app: string | undefined,
  dataset: { name: string; from?: { source: string } | null },
): string | undefined {
  if (!app) return undefined;
  const source = boardFor(list, dataset.from?.source, dataset.name);
  return source ? sourceDashboard(source, app, dataset.name) : undefined;
}

/** Opens a page of another app in the whole window (the core's shell), not inside this frame. */
export function openTop(href: string) {
  (window.top ?? window).location.assign(href);
}

/** The states worth asking again for, until they settle. */
export const settling = (state: SourceDashboardState | undefined) =>
  state === "creating" || state === "removing";
