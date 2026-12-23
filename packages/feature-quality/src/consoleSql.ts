import { createSignal } from "solid-js";
import { format, type SqlLanguage } from "sql-formatter";

/**
 * How the console writes for an engine its statements run on (decision
 * 0090, ruling 118): the formatter's dialect, the first statement and a
 * namespace's listing, each over the buckets' catalogs by their names (core
 * decision 0112's amendment of 2026-12-23: no bucket without a name, every
 * bucket listed). Trino is the one today; another engine is one more entry.
 */
interface Dialect {
  language: SqlLanguage;
  /** What the console starts with: every catalog's tables. */
  first: (catalogs: string[]) => string;
  /** A namespace's tables in a catalog, given its name as a quoted literal. */
  tables: (catalog: string, literal: string) => string;
}

const quoted = (n: string) => `"${n.replace(/"/g, '""')}"`;

const DIALECTS: Record<string, Dialect> = {
  trino: {
    language: "trino",
    first: (catalogs) =>
      catalogs
        .map(
          (c) =>
            `SELECT table_catalog, table_schema, table_name FROM ${quoted(c)}.information_schema.tables WHERE table_schema <> 'information_schema'`,
        )
        .join(" UNION ALL ") + " ORDER BY 1, 2, 3",
    tables: (catalog, literal) =>
      `SELECT table_name FROM ${quoted(catalog)}.information_schema.tables WHERE table_schema = ${literal} ORDER BY 1`,
  },
};

/** The engine the console's statements run on, once the API has said it. */
const [engine, setEngine] = createSignal<string>();
export { engine, setEngine };

/** A bucket's catalog the console reads, as the API lists it: the schemas of it the asker may read. */
export interface ConsoleCatalogView {
  bucket: string;
  catalog: string;
  schemas: string[];
}

/** The catalogs the console reads, `qd-lake`'s first, once the API has said them. */
const [catalogs, setCatalogs] = createSignal<ConsoleCatalogView[]>([]);
export { catalogs, setCatalogs };

/**
 * The catalog a lake namespace is read through: its bucket's when known,
 * else the one whose schemas have it (a dataset's layers are in one bucket),
 * else the first listed; `undefined` before the API has said any.
 */
export function catalogOf(namespace: string, bucket?: string | null): string | undefined {
  const all = catalogs();
  return (
    (bucket ? all.find((c) => c.bucket === bucket) : undefined) ??
    all.find((c) => c.schemas.includes(namespace)) ??
    all[0]
  )?.catalog;
}

const dialect = (): Dialect | undefined => {
  const e = engine();
  return e !== undefined && Object.hasOwn(DIALECTS, e) ? DIALECTS[e] : undefined;
};

/** A statement laid out as its engine reads it; `undefined` if it cannot be read or the engine is not known. */
export function formatted(text: string): string | undefined {
  const d = dialect();
  if (!d) return undefined;
  try {
    return format(text, { language: d.language, keywordCase: "upper", tabWidth: 2 });
  } catch {
    return undefined;
  }
}

/** A lake table's records, as the console first asks them: through its bucket's catalog. */
export function tableQuery(namespace: string, table: string, bucket?: string | null): string {
  const catalog = catalogOf(namespace, bucket);
  const name = [catalog, namespace, table]
    .filter((n): n is string => n !== undefined)
    .map(quoted)
    .join(".");
  const plain = `SELECT * FROM ${name} LIMIT 100`;
  return formatted(plain) ?? plain;
}

/** A lake namespace's tables, as the console first asks them; `undefined` while the engine or its catalog is not known. */
export function schemaQuery(namespace: string, bucket?: string | null): string | undefined {
  const d = dialect();
  const catalog = catalogOf(namespace, bucket);
  if (!d || catalog === undefined) return undefined;
  const plain = d.tables(catalog, `'${namespace.replace(/'/g, "''")}'`);
  return formatted(plain) ?? plain;
}

/** What the console starts with: every catalog's tables; `undefined` while the engine or the catalogs are not known. */
export function firstStatement(): string | undefined {
  const d = dialect();
  const all = catalogs().map((c) => c.catalog);
  if (!d || all.length === 0) return undefined;
  const plain = d.first(all);
  return formatted(plain) ?? plain;
}
