/**
 * A source's seed (decision 0110): the steps its configuration
 * repository's command sowed into the source's server and recorded here.
 * Read only from the app: sowing and undoing are the command's.
 */

import { type components } from "@knime-orchestador/api-client";
import { api, done } from "./apiCore";

export type SeedHistory = components["schemas"]["SeedHistory"];
export type SeedStep = components["schemas"]["SeedStep"];
export type SeedEvent = components["schemas"]["SeedEvent"];

export const seedApi = {
  /** Its steps and events, newest first. */
  history: (name: string) =>
    done(api.GET("/quality/sources/{name}/seed", { params: { path: { name } } })),
};
