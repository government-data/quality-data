/**
 * A source's loads watched (decision 0115): each table's (or files set's)
 * newest loads, the band the next is judged against, the loads out of
 * range and the source's settings (`monitoring:` in the catalog, on
 * `main`). Accepting a load out of range teaches it; dismissing keeps it
 * out.
 */

import type { components } from "@knime-orchestador/api-client";
import { api, csrf, done } from "./apiCore";

export type MonitoringView = components["schemas"]["MonitoringView"];
export type SeriesView = components["schemas"]["SeriesView"];
export type LoadRow = components["schemas"]["LoadRow"];
export type AnomalyRow = components["schemas"]["AnomalyRow"];
export type SettingsBody = components["schemas"]["SettingsBody"];
export type RulesBody = components["schemas"]["RulesBody"];
export type OverridesBody = components["schemas"]["OverridesBody"];

const at = (source: string) => ({ params: { path: { source } } });

export const loadsApi = {
  view: (source: string) => done(api.GET("/quality/sources/{source}/monitoring", at(source))),
  save: (source: string, body: SettingsBody) =>
    done(
      api.PUT("/quality/sources/{source}/monitoring", {
        ...at(source),
        body,
        headers: csrf(),
      }),
    ),
  decide: (source: string, id: string, what: "accept" | "dismiss", reason?: string) => {
    const call = {
      params: { path: { source, id } },
      body: { reason: reason?.trim() || null },
      headers: csrf(),
    };
    return done(
      what === "accept"
        ? api.POST("/quality/sources/{source}/monitoring/anomalies/{id}/accept", call)
        : api.POST("/quality/sources/{source}/monitoring/anomalies/{id}/dismiss", call),
    );
  },
};

/** The page's path for a source. */
export const loadsPagePath = (source: string) =>
  `/quality/sources/${encodeURIComponent(source)}/monitoring`;
