import { createSignal, For, Show, type Component, type JSX } from "solid-js";
import type { DatasetOut } from "./api";
import {
  filterSchemas,
  matches,
  readsWhat,
  shownTables,
  tableVisible,
  TABLES_SHOWN,
  type SchemaNode,
  type TableNode,
} from "./explorer";
import { Branch } from "./Branch";
import { schemaMenu } from "./Console";
import { deleteMenu } from "./DeleteDialog";
import { openMenu, type MenuItem } from "./TreeMenu";
import { DatasetBranch } from "./DatasetBranch";
import { ExplorerTable } from "./ExplorerTable";
import { SourcesNavIcon } from "./NavIcon";
import { t } from "./i18n";

/** Whether a dataset is kept by the filter: by its name, what it reads or a field. */
/** A schema's name, and a lake schema's bucket by its name (core decision 0112's amendment). */
const SchemaLabel: Component<{ schema: SchemaNode }> = (props) => (
  <span class="qd-mono">
    {props.schema.name || "—"}
    <Show when={props.schema.bucket}>{(b) => <span class="qd-hint"> · {b()}</span>}</Show>
  </span>
);

export const datasetShown = (d: DatasetOut, query: string) =>
  !query.trim() || matches(query, d.name, readsWhat(d), ...d.fields.map((f) => f.field));

/**
 * A database's schemas, each with its tables; a table a dataset reads is
 * that dataset's node, in its place (one per dataset that reads it); those
 * the filter leaves out hidden.
 */
export const Schemas: Component<{
  schemas: SchemaNode[];
  /** The schemas and `schema.table`s the filter keeps by their names. */
  shown: Set<string>;
  source?: string;
  /** Another database of the source's server (decision 0108); none: its own. */
  database?: string;
  datasets: DatasetOut[];
  query: string;
  pipelines: boolean;
  /** A source's schema's menu: _Map tables_ for whoever may map; none, no menu. */
  mapsIn?: (schema: string) => MenuItem[];
  onMap?: (table: string) => void;
}> = (props) => {
  const byName = (name: string) => props.datasets.find((d) => d.name === name);
  // Every table shows with no filter, a source's unmapped ones dimmed
  // (their mark), to be mapped; a filter keeps those it names.
  const tableShown = (schema: string, table: TableNode) =>
    tableVisible({
      query: props.query,
      kept: props.shown.has(`${schema}.${table.name}`),
      datasetKept: table.datasets.some((n) => {
        const d = byName(n);
        return !!d && datasetShown(d, props.query);
      }),
    });
  return (
    <For each={props.schemas}>
      {(schema) => (
        <Branch
          id={`${props.source ?? schema.bucket ?? ""}/${schema.name}`}
          hidden={!schema.tables.some((t) => tableShown(schema.name, t))}
          class="qd-tree-schema"
          open={!!props.query.trim()}
          onMenu={(e) =>
            openMenu(
              e,
              props.source
                ? (props.mapsIn?.(schema.name) ?? [])
                : [
                    ...schemaMenu(schema.name, schema.tables),
                    ...deleteMenu({ namespace: schema.name, tables: schema.tables.length }),
                  ],
            )
          }
          menuButton={!!props.source && !!props.mapsIn?.(schema.name).length}
          label={<SchemaLabel schema={schema} />}
        >
          {() => {
            // A schema of many tables shows them a page at a time.
            const [limit, setLimit] = createSignal(TABLES_SHOWN);
            const tables = () => shownTables(schema.tables, props.query, limit());
            const left = () => schema.tables.length - tables().length;
            return (
              <>
                <For each={tables()}>
                  {(table) => (
                    <Show
                      when={table.datasets.length && props.source}
                      fallback={
                        <ExplorerTable
                          table={table}
                          source={props.source}
                          database={props.database}
                          hidden={!tableShown(schema.name, table)}
                          datasets={props.datasets}
                          onMap={props.onMap}
                        />
                      }
                    >
                      <For each={table.datasets}>
                        {(name) => (
                          <Show when={byName(name)}>
                            {(d) => (
                              <Show
                                when={
                                  datasetShown(d(), props.query) || tableShown(schema.name, table)
                                }
                              >
                                <DatasetBranch dataset={d()} pipelines={props.pipelines} inPlace />
                              </Show>
                            )}
                          </Show>
                        )}
                      </For>
                    </Show>
                  )}
                </For>
                <Show when={left() > 0}>
                  <li class="qd-tree-note">
                    <button
                      type="button"
                      class="qd-link"
                      onClick={() => setLimit((n) => n + TABLES_SHOWN)}
                    >
                      {t("quality:explorer.showMore", {
                        count: Math.min(left(), TABLES_SHOWN),
                        left: left(),
                      })}
                    </button>
                  </li>
                </Show>
              </>
            );
          }}
        </Branch>
      )}
    </For>
  );
};

/** The tables a listing has, kept by the filter, as `schema` and `schema.table`. */
export const keptBy = (schemas: SchemaNode[], query: string) =>
  new Set(
    filterSchemas(schemas, query).flatMap((s) => [
      s.name,
      ...s.tables.map((t) => `${s.name}.${t.name}`),
    ]),
  );

/** The level of a source's database, between its server and its schemas, when it reads one. */
export const InDatabase: Component<{
  id: string;
  database?: string;
  /** Its menu (_Map tables_); empty: none. */
  menu?: MenuItem[];
  children: () => JSX.Element;
}> = (props) => (
  <Show when={props.database} fallback={props.children()}>
    {(db) => (
      <Branch
        id={`${props.id}/+database`}
        class="qd-tree-schema"
        open
        onMenu={(e) => openMenu(e, props.menu ?? [])}
        menuButton={!!props.menu?.length}
        label={
          <span>
            <span class="qd-tree-icon">
              <SourcesNavIcon size={14} />
            </span>
            <span class="qd-mono">{db()}</span>
          </span>
        }
      >
        {props.children}
      </Branch>
    )}
  </Show>
);
