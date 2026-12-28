import { Show, For, type Component } from "solid-js";
import { A } from "@solidjs/router";
import type { DatasetOut } from "./api";
import { bronzeOf, queryMenu, type LakeTable } from "./Console";
import { deleteMenu, type Deleting } from "./DeleteDialog";
import { MapTable } from "./MapTable";
import { openMenu, type MenuItem } from "./TreeMenu";
import { openMapOf } from "./mapOpen";
import { MapStateMark, openMapMenu } from "./MapState";
import { Branch } from "./Branch";
import { pick, picked, reveal } from "./explorerCache";
import { newDataset, readColumns, type TableNode } from "./explorer";
import { t } from "./i18n";
import { ColumnLeaf, Info, MarkOf } from "./TreeLeaves";

/** Where a table is in the tree: its source (none for the lake), schema and name. */
const tablePlace = (source: string | undefined, table: TableNode) =>
  `${source ?? ""}/${table.schema}.${table.name}`;

/** A link to the dataset that reads a table: its node in the lake, opened (decision 0049). */
const DatasetLink: Component<{ name: string }> = (props) => (
  <button
    type="button"
    class="qd-link qd-tree-goto"
    title={t("quality:explorer.openDataset", { name: props.name })}
    onClick={(e) => {
      e.preventDefault();
      reveal(props.name);
    }}
  >
    → {props.name}
  </button>
);

/** What deleting a table deletes: a source's table, its dataset; a table of the lake, itself. */
function deletesOf(source: string | undefined, table: TableNode): Deleting | undefined {
  if (!source) return { namespace: table.schema, table: table.name };
  const d = table.datasets[0];
  return d ? { dataset: d } : undefined;
}

/** A source's table's records, now (decision 0049). */
const RecordsLink: Component<{ source?: string; database?: string; table: TableNode }> = (
  props,
) => (
  <A
    class="qd-link qd-tree-goto"
    href={`/quality/records?${new URLSearchParams({
      source: props.source ?? "",
      ...(props.database ? { database: props.database } : {}),
      schema: props.table.schema,
      table: props.table.name,
    }).toString()}`}
  >
    {t("quality:records.open")}
  </A>
);

/**
 * A source's table no dataset reads: _Map this table_ in its menu too,
 * unless a map of it is open (in course, waiting for review, or failed:
 * retried from its own menu).
 */
const mapMenu = (table: TableNode, onMap?: (table: string) => void, busy = false): MenuItem[] =>
  onMap && table.mark === "unread" && !busy
    ? [{ label: t("quality:explorer.map"), run: () => onMap(`${table.schema}.${table.name}`) }]
    : [];

/**
 * A table of the tree, browsed (decision 0049): its marks, a link to each
 * dataset that reads it and, opened, its columns with their types; a table
 * no mapping reads offers to map it. Rules are under the dataset, never
 * here.
 */
export const ExplorerTable: Component<{
  /** None for the lake. */
  source?: string;
  /** Another database of the source's server (decision 0108); none: its own. */
  database?: string;
  table: TableNode;
  datasets: DatasetOut[];
  hidden?: boolean;
  onMap?: (table: string) => void;
}> = (props) => {
  // A table no dataset reads, but one of that name exists: nothing to start.
  const starts = () => {
    const start = newDataset(props.source, props.table);
    return start && !props.datasets.some((d) => d.name === start.dataset) ? start : undefined;
  };
  const read = () => readColumns(props.table, props.datasets);
  const place = () => tablePlace(props.source, props.table);
  // Where its records are in the lake: itself, or the bronze table of a
  // dataset that reads it.
  const inLake = (): LakeTable | undefined => {
    if (!props.source) return [props.table.schema, props.table.name, props.table.bucket];
    const d = props.datasets.find((x) => props.table.datasets.includes(x.name));
    return d && bronzeOf(d);
  };
  // Its map still open (decision 0111): in course, waiting for review, failed.
  const open = () =>
    props.source === undefined
      ? undefined
      : openMapOf(props.source, props.database, props.table.schema, props.table.name);
  const mapsIt = () => [
    ...(props.source ? openMapMenu(props.source, open()) : []),
    ...mapMenu(props.table, props.onMap, !!open()),
  ];
  return (
    <Branch
      onMenu={(e) =>
        openMenu(e, [
          ...mapsIt(),
          ...queryMenu(inLake()),
          ...deleteMenu(deletesOf(props.source, props.table)),
        ])
      }
      menuButton={mapsIt().length > 0}
      id={place()}
      hidden={props.hidden}
      selected={picked() === place()}
      onPick={(opened) => pick(place(), opened)}
      class={`qd-tree-table qd-tree--${props.table.mark}`}
      label={
        <span>
          <span class="qd-mono">{props.table.name}</span>{" "}
          <MapStateMark
            source={props.source}
            open={open()}
            table={props.table}
            database={props.database}
          />
          <Info source={props.source} database={props.database} table={props.table} />{" "}
          <For each={props.table.datasets}>{(name) => <DatasetLink name={name} />}</For>{" "}
          <Show when={props.source && props.table.mark !== "gone"}>
            <RecordsLink source={props.source} database={props.database} table={props.table} />{" "}
          </Show>
          <MarkOf mark={props.table.mark} />
        </span>
      }
    >
      {() => (
        <>
          <Show when={!props.onMap && starts()}>
            {(start) => (
              <li class="qd-tree-note">
                <MapTable
                  dataset={start().dataset}
                  columns={props.table.columns.map((c) => ({
                    name: c.name,
                    dataType: c.data_type,
                  }))}
                  start={start().table}
                />
              </li>
            )}
          </Show>
          <Show when={mapsIt().length > 0}>
            <li class="qd-tree-note qd-end">
              <For each={mapsIt()}>
                {(item) => (
                  <button type="button" class="fk-btn fk-btn--sm" onClick={() => item.run()}>
                    {item.label}
                  </button>
                )}
              </For>
            </li>
          </Show>
          <For each={props.table.columns}>
            {(column) => (
              <ColumnLeaf
                name={column.name}
                dataType={column.data_type}
                source={props.source}
                database={props.database}
                table={props.table}
                read={read().has(column.name.toLowerCase())}
              />
            )}
          </For>
        </>
      )}
    </Branch>
  );
};
