import { For, Show, type Component, type JSX } from "solid-js";
import type { DatasetOut } from "./api";
import { filterSchemas, matches, readsWhat, type SchemaNode, type TableNode } from "./explorer";
import { Branch } from "./Branch";
import { schemaMenu } from "./Console";
import { deleteMenu } from "./DeleteDialog";
import { openMenu } from "./TreeMenu";
import { DatasetBranch } from "./DatasetBranch";
import { ExplorerTable } from "./ExplorerTable";
import { SourcesNavIcon } from "./NavIcon";

/** Whether a dataset is kept by the filter: by its name, what it reads or a field. */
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
  onMap?: (table: string) => void;
}> = (props) => {
  const byName = (name: string) => props.datasets.find((d) => d.name === name);
  // A source's table no dataset reads shows only when the filter asks for
  // it (to map it); the tree is the datasets'.
  const tableShown = (schema: string, table: TableNode) =>
    (props.shown.has(`${schema}.${table.name}`) &&
      (!props.source || table.datasets.length > 0 || !!props.query.trim())) ||
    table.datasets.some((n) => {
      const d = byName(n);
      return !!d && !!props.query.trim() && datasetShown(d, props.query);
    });
  return (
    <For each={props.schemas}>
      {(schema) => (
        <Branch
          id={`${props.source ?? ""}/${schema.name}`}
          hidden={!schema.tables.some((t) => tableShown(schema.name, t))}
          class="qd-tree-schema"
          open={!!props.query.trim()}
          onMenu={(e) =>
            !props.source &&
            openMenu(e, [
              ...schemaMenu(schema.name, schema.tables),
              ...deleteMenu({ namespace: schema.name, tables: schema.tables.length }),
            ])
          }
          label={<span class="qd-mono">{schema.name || "—"}</span>}
        >
          {() => (
            <For each={schema.tables}>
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
                            when={datasetShown(d(), props.query) || tableShown(schema.name, table)}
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
          )}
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
  children: () => JSX.Element;
}> = (props) => (
  <Show when={props.database} fallback={props.children()}>
    {(db) => (
      <Branch
        id={`${props.id}/+database`}
        class="qd-tree-schema"
        open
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
