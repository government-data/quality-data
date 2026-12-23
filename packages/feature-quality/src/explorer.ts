/**
 * The explorer's tree (decisions 0043 and 0049), pure: every source, the
 * lake among them, normalised to source → schema → table → column, and each
 * dataset a node of the lake with its fields and the rules that read them,
 * from the listings (0042's shape), the datasets' `from` and fields, and
 * the fields each rule reads. Names compare in any case, as catalogs
 * fold them differently.
 */

import type {
  DatabaseView,
  DatasetOut,
  ListingView,
  RulesOut,
  SourceColumn,
  SourceTable,
} from "./api";
import { validName } from "./sources";

/** What a table or column is: read by a mapping, read by none, or read and no longer listed. */
export type Mark = "read" | "unread" | "gone";

export interface TableNode {
  schema: string;
  name: string;
  /** The lake's bucket it is in (a lake table; none for a source's). */
  bucket?: string | null;
  /** As the last listing has them; none for a table gone. */
  columns: SourceColumn[];
  /** The datasets that read it. */
  datasets: string[];
  mark: Mark;
  /**
   * Its columns are not known (its source not listed, or not to be read by
   * this person): those its datasets' fields read, with no type.
   */
  unknown?: boolean;
}

export interface SchemaNode {
  name: string;
  /**
   * The lake's bucket it is in: each bucket's schemas apart, by its name
   * (core decision 0112's amendment of 2026-12-23); none for a source's.
   */
  bucket?: string | null;
  tables: TableNode[];
}

/** A rule as the tree shows it: by its file, and the other fields it reads. */
export interface RuleLeaf {
  id: string;
  file: string;
  also: string[];
}

export interface ColumnNode {
  name: string;
  /** None for a column gone. */
  dataType?: string;
  /** The mapping's fields that read it. */
  fields: string[];
  rules: RuleLeaf[];
  mark: Mark;
  /** A field reads it and no rule checks that field. */
  gap: boolean;
}

/** A derived field, the fields it comes from, and its rules. */
export interface DerivedNode {
  field: string;
  from: string[];
  rules: RuleLeaf[];
}

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

/** Tables grouped by bucket and schema, both in name order (a source's tables have no bucket). */
function bySchema(tables: TableNode[]): SchemaNode[] {
  const schemas = new Map<string, TableNode[]>();
  const key = (t: TableNode) => `${t.schema}\u0000${t.bucket ?? ""}`;
  for (const table of tables) schemas.set(key(table), [...(schemas.get(key(table)) ?? []), table]);
  return [...schemas]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([, tables]) => ({
      name: tables[0].schema,
      ...(tables[0].bucket ? { bucket: tables[0].bucket } : {}),
      tables: tables.sort((a, b) => a.name.localeCompare(b.name)),
    }));
}

/** Whether `dataset` reads `table` of `source`; a `from` without a schema reads it in any. */
function reads(dataset: DatasetOut, source: string, table: SourceTable): boolean {
  const from = dataset.from;
  if (!from || from.source !== source) return false;
  return same(from.table, table.name) && (!from.schema || same(from.schema, table.schema));
}

/**
 * The database a source's server holds, the level between the server and
 * its schemas: its `database`, or Oracle's `service`.
 */
export function databaseOf(fields: Record<string, string>): string | undefined {
  return fields.database || fields.service || undefined;
}

/**
 * A source's schemas and tables: each table with the datasets that read it,
 * and the tables a dataset reads that the listing does not have, gone. Until
 * the source is listed nothing is gone.
 */
export function sourceSchemas(
  source: string,
  listing: ListingView,
  datasets: DatasetOut[],
): SchemaNode[] {
  const tables: TableNode[] = listing.tables.map((table) => {
    const by = datasets.filter((d) => reads(d, source, table)).map((d) => d.name);
    return { ...table, datasets: by, mark: by.length ? "read" : "unread" };
  });
  if (listing.state !== "none" && !listing.truncated) {
    for (const d of datasets) {
      const from = d.from;
      if (!from || from.source !== source || listing.tables.some((t) => reads(d, source, t)))
        continue;
      tables.push({
        schema: from.schema ?? "",
        name: from.table,
        columns: [],
        datasets: [d.name],
        mark: "gone",
      });
    }
  }
  return bySchema(tables);
}

/** The table a dataset is started from, and the dataset's name. */
export interface NewDataset {
  dataset: string;
  table: { source?: string; table: string };
}

/**
 * A table's name as a dataset's (decision 0108): its words apart by `_`,
 * in lower case (`DetalladoOperaciones`, `detallado_operaciones`).
 */
export function datasetName(table: string): string {
  return table
    .replace(/([a-z0-9])([A-Z])/g, "$1_$2")
    .replace(/([A-Z]+)([A-Z][a-z])/g, "$1_$2")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "_")
    .replace(/^_+|_+$/g, "");
}

/**
 * A source table's full name (decision 0108): `database.schema.table` when
 * the source reads a database, else `schema.table`.
 */
export function fullName(table: { schema: string; name: string }, database?: string): string {
  return [database, table.schema, table.name].filter(Boolean).join(".");
}

/**
 * The dataset a table no dataset reads would start (decision 0043, _Add to
 * the mapping_): in the lake, the one its `<dataset>_bronze` namespace
 * names; in a source, one named as its table (0108), read by its full name.
 */
export function newDataset(
  source: string | undefined,
  table: TableNode,
  database?: string,
): NewDataset | undefined {
  if (!source) {
    const dataset = table.schema.endsWith("_bronze") ? table.schema.slice(0, -7) : "";
    return validName(dataset) ? { dataset, table: { table: table.name } } : undefined;
  }
  const dataset = datasetName(table.name);
  return validName(dataset)
    ? { dataset, table: { source, table: fullName(table, database) } }
    : undefined;
}

/** A dataset's namespace in the lake. */
const bronzeOf = (dataset: string) => `${dataset}_bronze`;

/** Whether `table` of the lake is `dataset`'s bronze table. */
const writes = (dataset: DatasetOut, table: SourceTable) =>
  !!dataset.bronze &&
  same(table.schema, bronzeOf(dataset.name)) &&
  same(table.name, dataset.bronze);

/** The lake's namespaces and tables, each with the datasets whose bronze table it is. */
export function lakeTables(listing: ListingView, datasets: DatasetOut[]): SchemaNode[] {
  const tables: TableNode[] = listing.tables.map((table) => {
    const by = datasets.filter((d) => writes(d, table)).map((d) => d.name);
    return { ...table, datasets: by, mark: by.length ? "read" : "unread" };
  });
  return bySchema(tables);
}

/**
 * The lake's tables the explorer lists, to map (decision 0049): those no
 * dataset reads; a dataset's bronze table is its node, not a second entry.
 */
export function lakeSchemas(listing: ListingView, datasets: DatasetOut[]): SchemaNode[] {
  return lakeTables(listing, datasets)
    .map((s) => ({ ...s, tables: s.tables.filter((t) => t.mark === "unread") }))
    .filter((s) => s.tables.length > 0);
}

/**
 * The table a dataset's node shows its fields against (decision 0049): its
 * source's table as `listing` has it, or its bronze table in the lake's;
 * without either (not listed, or not to be seen), its fields' columns with
 * no type; gone if the listing is there and lacks it.
 */
export function datasetTable(dataset: DatasetOut, listing?: ListingView): TableNode {
  const from = dataset.from;
  const found = listing?.tables.find((t) =>
    from ? reads(dataset, from.source, t) : writes(dataset, t),
  );
  if (found) return { ...found, datasets: [dataset.name], mark: "read" };
  const listed = !!listing && listing.state !== "none" && !listing.truncated;
  return {
    schema: from ? (from.schema ?? "") : bronzeOf(dataset.name),
    name: from ? from.table : (dataset.bronze ?? dataset.name),
    columns: listed ? [] : dataset.fields.map((f) => ({ name: f.column, data_type: "" })),
    datasets: [dataset.name],
    mark: listed ? "gone" : "read",
  };
}

/**
 * What a dataset reads, said in a line: `source · database.schema.table`
 * (as much of the name as its mapping gives), or its bronze table.
 */
export function readsWhat(dataset: DatasetOut): string {
  const from = dataset.from;
  if (!from) return `${bronzeOf(dataset.name)}.${dataset.bronze ?? dataset.name}`;
  return `${from.source} · ${[from.database, from.schema, from.table].filter(Boolean).join(".")}`;
}

/** The columns of a source's table some dataset's field reads, in lower case. */
export function readColumns(table: TableNode, datasets: DatasetOut[]): Set<string> {
  return new Set(
    datasets
      .filter((d) => table.datasets.includes(d.name))
      .flatMap((d) => d.fields.map((f) => f.column.toLowerCase())),
  );
}

/** Every rule of a dataset's files, by its file. */
function leaves(rules: RulesOut): (RuleLeaf & { field?: string | null; reads: string[] })[] {
  return rules.files.flatMap((f) =>
    f.rules.map((r) => ({ id: r.id, file: f.file, also: [], field: r.field, reads: r.reads })),
  );
}

/**
 * A table's columns as `dataset` reads them: each with its fields and, under
 * it, the rules that read them, a rule of several fields under each, marked
 * with the others; the columns its fields read that the table does not
 * have, gone; and the derived fields, each with its rules, apart.
 */
export function columnsOf(
  table: TableNode,
  dataset: DatasetOut,
  rules: RulesOut | undefined,
): { columns: ColumnNode[]; derived: DerivedNode[] } {
  const all = rules ? leaves(rules) : [];
  const mapped = new Set(dataset.fields.map((f) => f.field));
  const onColumn = all.filter((r) => !r.field || mapped.has(r.field));
  const leaf = (r: (typeof all)[number], field: string): RuleLeaf => ({
    id: r.id,
    file: r.file,
    also: r.reads.filter((f) => f !== field),
  });
  const node = (name: string, dataType: string | undefined): ColumnNode => {
    const fields = dataset.fields.filter((f) => same(f.column, name)).map((f) => f.field);
    const ruled = fields.flatMap((field) =>
      onColumn.filter((r) => r.reads.includes(field)).map((r) => leaf(r, field)),
    );
    const mark: Mark = !fields.length ? "unread" : dataType === undefined ? "gone" : "read";
    return { name, dataType, fields, rules: ruled, mark, gap: fields.length > 0 && !ruled.length };
  };
  const columns = table.columns.map((c) => node(c.name, c.data_type));
  for (const f of dataset.fields) {
    if (!columns.some((c) => same(c.name, f.column))) columns.push(node(f.column, undefined));
  }
  // Every derived field the global rules declare, with a rule or not; then
  // those only a rule names (a draft's, say).
  const derived = new Map<string, DerivedNode>();
  for (const d of rules?.derived ?? []) {
    if (!mapped.has(d.field)) derived.set(d.field, { field: d.field, from: d.reads, rules: [] });
  }
  for (const r of all) {
    if (!r.field || mapped.has(r.field)) continue;
    const d = derived.get(r.field) ?? { field: r.field, from: r.reads, rules: [] };
    d.rules.push({ id: r.id, file: r.file, also: r.reads.filter((f) => !d.from.includes(f)) });
    derived.set(r.field, d);
  }
  return { columns, derived: [...derived.values()] };
}

/** Whether `name` holds every word of `query`, any case; an empty query, everything. */
export function matches(query: string, ...names: string[]): boolean {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const text = names.join(" ").toLowerCase();
  return words.every((w) => text.includes(w));
}

/**
 * The schemas whose tables match `query` by schema, table or a column's
 * name, each with only those tables; all of them for an empty query.
 */
export function filterSchemas(schemas: SchemaNode[], query: string): SchemaNode[] {
  if (!query.trim()) return schemas;
  return schemas
    .map((s) => ({
      ...s,
      tables: s.tables.filter(
        (t) => matches(query, s.name, t.name) || t.columns.some((c) => matches(query, c.name)),
      ),
    }))
    .filter((s) => s.tables.length > 0);
}

/**
 * Where a table's properties open, and a column's among them; a table of
 * the lake has no source, one of another database of its server says it.
 */
export function propertiesPath(at: {
  source?: string;
  database?: string;
  schema: string;
  table: string;
  column?: string;
}): string {
  const q = new URLSearchParams();
  if (at.source) q.set("source", at.source);
  if (at.database) q.set("database", at.database);
  q.set("schema", at.schema);
  q.set("table", at.table);
  if (at.column) q.set("column", at.column);
  return `/quality/table?${q.toString()}`;
}

/** The table `schema.table` among `schemas`, in any case. */
export function findTable(
  schemas: SchemaNode[],
  schema: string,
  table: string,
): TableNode | undefined {
  return schemas.find((s) => same(s.name, schema))?.tables.find((t) => same(t.name, table));
}

/**
 * A source's schemas with every dataset that reads it in its place: a
 * dataset whose table the listing lacks (not listed yet, or cut short) gets
 * its table, so it is never out of the tree; a gone one is already there.
 */
export function withDatasets(
  schemas: SchemaNode[],
  source: string,
  datasets: DatasetOut[],
): SchemaNode[] {
  const placed = new Set(schemas.flatMap((s) => s.tables.flatMap((t) => t.datasets)));
  const missing: TableNode[] = datasets
    .filter((d) => d.from?.source === source && !placed.has(d.name))
    .map((d) => ({
      schema: d.from!.schema ?? "",
      name: d.from!.table,
      columns: d.fields.map((f) => ({ name: f.column, data_type: "" })),
      datasets: [d.name],
      mark: "read",
      unknown: true,
    }));
  if (!missing.length) return schemas;
  const tables = schemas.flatMap((s) => s.tables.map((t) => ({ ...t })));
  for (const m of missing) {
    const twin = tables.find(
      (t) => same(t.schema, m.schema) && same(t.name, m.name) && t.mark !== "gone",
    );
    if (!twin) {
      tables.push(m);
      continue;
    }
    twin.datasets = [...twin.datasets, ...m.datasets];
    if (twin.unknown) {
      const more = m.columns.filter((c) => !twin.columns.some((k) => same(k.name, c.name)));
      twin.columns = [...twin.columns, ...more];
    }
  }
  return bySchema(tables);
}

/** The datasets read from no source: their bronze tables are the lake's own. */
export const lakeOnly = (datasets: DatasetOut[]) => datasets.filter((d) => !d.from);

/**
 * The datasets read from a source not among `seen` (the sources the person
 * may open, and those declared): a person who may see a dataset but not its
 * source reaches it here.
 */
export const fromUnseen = (datasets: DatasetOut[], seen: string[]) =>
  datasets.filter((d) => !!d.from && !seen.includes(d.from.source));

/**
 * The datasets that read a database of `source`'s server (decision 0108):
 * `database` (none: the source's own, `own`), as each mapping's full name
 * says; a name without a database reads the source's own.
 */
export function inDatabase(
  datasets: DatasetOut[],
  source: string,
  own: string | undefined,
  database?: string,
): DatasetOut[] {
  return datasets.filter((d) => {
    const from = d.from;
    if (!from || from.source !== source) return false;
    const reads = from.database ?? undefined;
    if (database === undefined) return !reads || (!!own && same(reads, own));
    return !!reads && same(reads, database) && !(own && same(reads, own));
  });
}

/**
 * The datasets a listing of `database` of `source`'s server can hold
 * (decision 0108): the source's own database whether it is named or not,
 * else that other database. A dataset of another database is not in the
 * listing, so it is not "gone" from it.
 */
export function readersIn(
  datasets: DatasetOut[],
  source: string,
  own: string | undefined,
  database?: string,
): DatasetOut[] {
  const other = database && !(own && same(own, database)) ? database : undefined;
  return inDatabase(datasets, source, own, other);
}

/** A database of a server other than its source's own, as the tree shows it. */
export interface OtherDatabase {
  name: string;
  /** It has a catalog and a listing of its own (opened or mapped). */
  opened: boolean;
}

/**
 * The databases of `source`'s server other than its own (decision 0108):
 * those its listing found and those opened, and any its datasets name not
 * listed yet (opened when its source was saved), once each, by name.
 */
export function otherDatabases(
  source: string,
  own: string | undefined,
  listed: DatabaseView[],
  datasets: DatasetOut[],
): OtherDatabase[] {
  const out: OtherDatabase[] = [];
  const add = (name: string, opened: boolean) => {
    if (own && same(name, own)) return;
    const there = out.find((d) => same(d.name, name));
    if (there) there.opened = there.opened || opened;
    else out.push({ name, opened });
  };
  for (const d of listed) if (!d.own) add(d.name, d.opened);
  for (const d of datasets) {
    const db = d.from?.source === source ? d.from.database : undefined;
    if (db) add(db, true);
  }
  return out.sort((a, b) => a.name.localeCompare(b.name));
}

/** How many tables a schema shows before _Show more_ (a database may have thousands). */
export const TABLES_SHOWN = 100;

/**
 * Whether the tree shows a table: with no filter, every table (a source's
 * unmapped ones too, dimmed, to be mapped); with one, those whose schema,
 * name or a column it keeps, or that a kept dataset reads.
 */
export function tableVisible(at: {
  query: string;
  /** The filter keeps `schema.table` by its names. */
  kept: boolean;
  /** A dataset that reads it is kept by the filter. */
  datasetKept: boolean;
}): boolean {
  return !at.query.trim() || at.kept || at.datasetKept;
}

/**
 * The tables a schema shows: with no filter, the first `limit` (mapped ones
 * first, then by name as listed); with one, every one kept (a filter
 * narrows them already).
 */
export function shownTables(tables: TableNode[], query: string, limit: number): TableNode[] {
  if (query.trim() || tables.length <= limit) return tables;
  const mapped = tables.filter((t) => t.datasets.length > 0);
  const rest = tables.filter((t) => t.datasets.length === 0);
  return [...mapped, ...rest].slice(0, Math.max(limit, mapped.length));
}
