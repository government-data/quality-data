/**
 * A dataset's dashboard is BI's (decision 0103): the BI module's quality
 * dashboard, `qd-quality-es`, with the dataset chosen in its dataset filter
 * through Superset's `native_filters` parameter (as the campaigns' digest
 * links the owners' one), linked only for whoever may open BI.
 */

/** The data quality dashboard, a page of the BI module on this site. */
export const QUALITY_DASHBOARD = "/bi/superset/dashboard/qd-quality-es/";
/** Its dataset filter (the module's `NATIVE_FILTER-<key>`), on column `dataset`. */
const DATASET_FILTER = "NATIVE_FILTER-dataset";
/** Where the BI module's pages are: its menu entry's path. */
const BI = "/bi/";

/** `raw` as a rison string, quoted. */
const rison = (raw: string) => `'${raw.replace(/!/g, "!!").replace(/'/g, "!'")}'`;

/** `raw` percent-encoded for a query value, every character but the unreserved. */
const encoded = (raw: string) =>
  encodeURIComponent(raw).replace(
    /[!'()*]/g,
    (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`,
  );

/**
 * The quality dashboard with its dataset filter set to `dataset`: opened in
 * Government Data's frame of the BI module (`/apps/<app>/…`, so the top bar
 * and its apps' menu stay), or its own path without the module's id.
 */
export function qualityDashboard(dataset: string, app?: string): string {
  const v = rison(dataset);
  const filters =
    `(${DATASET_FILTER}:(extraFormData:(filters:!((col:dataset,op:IN,val:!(${v})))),` +
    `filterState:(label:${v},validateStatus:!f,value:!(${v})),id:${DATASET_FILTER},ownState:()))`;
  const path = `${QUALITY_DASHBOARD}?native_filters=${encoded(filters)}`;
  return app ? `/apps/${encodeURIComponent(app)}/${path.slice(BI.length)}` : path;
}

/** One of the person's apps, as `/api/settings/account/apps` lists them. */
interface App {
  kind?: string;
  id?: string;
  url?: string;
}

/**
 * The BI module's id if the person may open it: it is among their apps
 * (the avatar's menu lists it only to whoever holds the action its entry
 * requires); none otherwise. It hides a link and grants nothing: Superset
 * asks again.
 */
export async function opensBi(): Promise<string | undefined> {
  const r = await fetch("/api/settings/account/apps", { credentials: "same-origin" });
  if (!r.ok) return undefined;
  const { apps } = (await r.json()) as { apps?: App[] };
  return (apps ?? []).find((a) => a.kind === "module" && !!a.url?.startsWith(BI) && a.id)?.id;
}

/** The owners' dashboard (decision 0112), a page of the BI module on this site. */
export const OWNERS_DASHBOARD = "/bi/superset/dashboard/qd-owners-es/";

/** The owners' dashboard, in Government Data's frame of the BI module when its id is known. */
export function ownersDashboard(app?: string): string {
  return app
    ? `/apps/${encodeURIComponent(app)}/${OWNERS_DASHBOARD.slice(BI.length)}`
    : OWNERS_DASHBOARD;
}

/** A source's quality dashboard (decision 0116): `qd-src-<source>`, made by the BI module. */
export function sourceDashboard(source: string, app?: string): string {
  const path = `/bi/superset/dashboard/qd-src-${encodeURIComponent(source)}/`;
  return app ? `/apps/${encodeURIComponent(app)}/${path.slice(BI.length)}` : path;
}
