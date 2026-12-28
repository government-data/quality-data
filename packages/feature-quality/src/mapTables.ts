/**
 * _Map tables_ of a database or schema of a source (decisions 0042, 0053,
 * 0108, 0111), pure: its listed tables, each with the datasets that read it,
 * and the names the ones picked would take.
 */

import type { DatasetOut } from "./api";
import { datasetName, fullName, matches, type SchemaNode } from "./explorer";
import { validName } from "./sources";

/** A listed table as the dialog shows it. */
export interface MapRow {
  schema: string;
  name: string;
  /** As a map names it: `database.schema.table`, or `schema.table` with no database. */
  ref: string;
  columns: number;
  /** The datasets that read it; none: it may be mapped. */
  datasets: string[];
}

/**
 * The listed tables of `schemas` (of `schema` only, when named), those a
 * filter keeps, by schema and name; a table no longer listed is left out.
 */
export function mapRows(
  schemas: SchemaNode[],
  database: string | undefined,
  schema?: string,
  query = "",
): MapRow[] {
  return schemas
    .filter((s) => schema === undefined || s.name.toLowerCase() === schema.toLowerCase())
    .flatMap((s) => s.tables)
    .filter((t) => t.mark !== "gone" && !t.unknown)
    .filter((t) => matches(query, `${t.schema}.${t.name}`))
    .map((t) => ({
      schema: t.schema,
      name: t.name,
      ref: fullName(t, database),
      columns: t.columns.length,
      datasets: t.datasets,
    }))
    .sort((a, b) => a.schema.localeCompare(b.schema) || a.name.localeCompare(b.name));
}

/** The dataset a picked table becomes by default: named as its table (0108). */
export const defaultName = (row: MapRow) => datasetName(row.name);

/** Why a dataset name may not be asked for: not valid, taken, or twice among those picked. */
export type NameProblem = "invalid" | "taken" | "twice";

/** Each picked table's name problem, by its `ref`; none when every one may be asked. */
export function nameProblems(
  picked: { ref: string; dataset: string }[],
  datasets: Pick<DatasetOut, "name">[],
): Map<string, NameProblem> {
  const out = new Map<string, NameProblem>();
  const taken = new Set(datasets.map((d) => d.name));
  const seen = new Map<string, number>();
  for (const p of picked) seen.set(p.dataset, (seen.get(p.dataset) ?? 0) + 1);
  for (const p of picked) {
    if (!validName(p.dataset)) out.set(p.ref, "invalid");
    else if (taken.has(p.dataset)) out.set(p.ref, "taken");
    else if ((seen.get(p.dataset) ?? 0) > 1) out.set(p.ref, "twice");
  }
  return out;
}
