/**
 * A source's quality dashboard (decision 0116): an opt-in check kept in the
 * source's document on `main`; the BI module keeps «Calidad · <fuente>» for
 * every source with it on.
 */

import type { components } from "@knime-orchestador/api-client";
import { api, csrf, done } from "./apiCore";

export type SourceDashboardView = components["schemas"]["SourceDashboardView"];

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
};
