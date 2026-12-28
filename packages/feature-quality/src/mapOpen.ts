/**
 * The maps of a source's tables still open (decision 0111), as the server
 * keeps them: queued or profiling, a proposal waiting for review, or
 * failed. The explorer marks each table by them, so a proposal is not lost
 * when its toast is closed or the page reloaded; a proposal or a failure
 * the person does not want is discarded.
 */

import { createSignal } from "solid-js";
import { type components } from "@knime-orchestador/api-client";
import { api, csrf, done } from "./apiCore";

export type OpenMap = components["schemas"]["OpenMap"];

export const openMapsApi = {
  /** The newest open map of each of the source's tables. */
  list: (name: string) =>
    done(api.GET("/quality/sources/{name}/maps", { params: { path: { name } } })),
  /** Puts aside a proposal (never published) or a failure. */
  discard: (job: string) =>
    done(api.POST("/quality/maps/{job}/discard", { params: { path: { job } }, headers: csrf() })),
};

/** The open maps, by source, as last asked. */
const [bySource, setBySource] = createSignal<ReadonlyMap<string, readonly OpenMap[]>>(new Map());

/** Asks again for the open maps of `source`; kept as they were when the call fails. */
export async function loadOpenMaps(source: string): Promise<void> {
  try {
    const maps = await openMapsApi.list(source);
    setBySource((all) => new Map(all).set(source, maps));
  } catch {
    // A source one may not view, or the server away: nothing marked.
  }
}

const same = (a: string | null | undefined, b: string | null | undefined) =>
  (a ?? "").toLowerCase() === (b ?? "").toLowerCase();

/**
 * The open map of a table, among `maps`: in `database` (none: the source's
 * own), `schema` and `name`, as the server names them case aside; a map
 * that named no schema matches the table by its name.
 */
export function findOpen(
  maps: readonly OpenMap[],
  database: string | undefined,
  schema: string,
  name: string,
): OpenMap | undefined {
  return maps.find(
    (m) =>
      same(m.database, database) &&
      same(m.name, name) &&
      (m.schema === "" || same(m.schema, schema)),
  );
}

/** The open map of a source's table, as last asked. */
export const openMapOf = (
  source: string,
  database: string | undefined,
  schema: string,
  name: string,
): OpenMap | undefined => findOpen(bySource().get(source) ?? [], database, schema, name);
