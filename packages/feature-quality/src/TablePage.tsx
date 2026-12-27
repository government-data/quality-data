import "./quality.css";
import { createResource, For, Show, type Component } from "solid-js";
import { A, useSearchParams } from "@solidjs/router";
import {
  lakeApi,
  may,
  QualityError,
  rulesApi,
  sourcesApi,
  type DatasetOut,
  type ListingView,
} from "./api";
import {
  columnsOf,
  databaseOf,
  findTable,
  readersIn,
  lakeTables,
  sourceSchemas,
  withDatasets,
  type TableNode,
} from "./explorer";
import { biOpens, mappings, ruled, rulesOf, who } from "./explorerCache";
import { t } from "./i18n";
import { LoadFailed } from "./Notify";
import { DeleteHost } from "./DeleteDialog";
import { DatasetProperties } from "./DatasetProperties";
import { boardLink, sourceDashboards, sourceDashboardsChanged } from "./sourceDashboardApi";
import { AddRuleLink } from "./AddRule";

const same = (a: string | undefined, b: string) => a?.toLowerCase() === b.toLowerCase();

/** A table's columns as one dataset reads them: type, field, mark and rules, the one asked marked. */
const DatasetColumnsTable: Component<{
  table: TableNode;
  dataset: DatasetOut;
  column?: string;
}> = (props) => {
  const [rules] = createResource(
    () => ({ dataset: props.dataset.name, n: ruled() }),
    (k) => rulesOf(k.dataset),
  );
  const columns = () => columnsOf(props.table, props.dataset, rules()).columns;
  const open = (file: string, id: string) =>
    `/quality/rules/${encodeURIComponent(props.dataset.name)}/${encodeURIComponent(file)}?rule=${encodeURIComponent(id)}`;
  return (
    <div class="qd-scroll">
      <table class="table qd-table">
        <thead>
          <tr>
            <th>{t("quality:explorer.props.column")}</th>
            <th>{t("quality:explorer.props.type")}</th>
            <th>{t("quality:explorer.props.field")}</th>
            <th>{t("quality:explorer.props.rules")}</th>
          </tr>
        </thead>
        <tbody>
          <For each={columns()}>
            {(c) => (
              <tr
                classList={{
                  "qd-row--chosen": same(props.column, c.name),
                  [`qd-tree--${c.mark}`]: true,
                }}
              >
                <td class="qd-mono">
                  {c.name}
                  <Show when={c.mark !== "read"}>
                    <small class={`qd-mark qd-mark--${c.mark}`}>
                      {t(`quality:explorer.mark.${c.mark}`)}
                    </small>
                  </Show>
                </td>
                <td class="qd-mono qd-hint">{c.dataType || "—"}</td>
                <td class="qd-mono">{c.fields.join(", ") || "—"}</td>
                <td>
                  <div class="qd-rules-cell">
                    <span class="qd-rules-cell__list">
                      <Show when={c.gap}>
                        <small class="qd-mark qd-mark--gap">{t("quality:explorer.mark.gap")}</small>
                      </Show>
                      <For each={c.rules}>
                        {(r, i) => (
                          <>
                            {i() > 0 && ", "}
                            <A class="qd-link qd-mono" href={open(r.file, r.id)}>
                              {r.id}
                            </A>
                          </>
                        )}
                      </For>
                    </span>
                    <span class="qd-rules-cell__add">
                      <For each={c.fields}>
                        {(field) => <AddRuleLink dataset={props.dataset.name} field={field} />}
                      </For>
                    </span>
                  </div>
                </td>
              </tr>
            )}
          </For>
        </tbody>
      </table>
    </div>
  );
};

/** Why the table, or its columns' types, are not shown: not listed, or the source not to be read. */
const Unread: Component<{ found: boolean; hidden: boolean; source?: string }> = (props) => (
  <>
    <Show when={!props.found}>
      <p class="qd-hint">
        {t(props.hidden ? "quality:explorer.props.noAccess" : "quality:explorer.props.notListed")}
      </p>
    </Show>
    <Show when={props.found && props.hidden}>
      <p class="qd-hint">
        {t("quality:explorer.props.sourceHidden", { source: props.source ?? "" })}
      </p>
    </Show>
  </>
);

/** The table asked, from its source's last listing (or the lake's), and the datasets. */
async function load(at: { source?: string; database?: string; schema: string; table: string }) {
  // A source a release declares has no listing until its credentials are
  // written (decision 0108): its datasets' tables still have properties.
  const unlisted = { state: "none", tables: [], truncated: false } as unknown as ListingView;
  // A person who may not read the source sees what its datasets read of it.
  let hidden = false;
  const [listing, datasets, sources] = await Promise.all([
    at.source
      ? sourcesApi.tables(at.source, at.database).catch((e: unknown) => {
          hidden = e instanceof QualityError && e.status === 403;
          return unlisted;
        })
      : lakeApi.tables(),
    rulesApi.datasets(),
    at.source ? sourcesApi.list().catch(() => []) : Promise.resolve([]),
  ]);
  const source = sources.find((s) => s.name === at.source);
  // Only the datasets that read this database of the server (decision 0108):
  // another database's dataset is not in this listing, so not "gone" from it.
  const mine =
    at.source && source
      ? readersIn(datasets, at.source, databaseOf(source.fields), at.database)
      : datasets;
  const schemas = at.source
    ? withDatasets(sourceSchemas(at.source, listing, mine), at.source, mine)
    : lakeTables(listing, datasets);
  return { table: findTable(schemas, at.schema, at.table), datasets, source, hidden };
}

/** The table the page reads, read again when a mapping changes here (the map form). */
const asked = (search: {
  source?: string;
  database?: string;
  schema?: string;
  table?: string;
}) => ({
  source: search.source,
  database: search.database,
  schema: search.schema ?? "",
  table: search.table ?? "",
  mappings: mappings(),
});

/**
 * A table's properties (decisions 0043 and 0108), chosen in the explorer
 * without a file: where it is, the datasets that read it with where each
 * comes from, its ETL and its lake tables, and its columns with their
 * types, fields, marks and the rules that read them; a column asked for
 * (`?column=`) marked. Each dataset links to its source's dashboard in BI
 * (decision 0116) when it is on and ready, for whoever may open it.
 */
export const TablePage: Component = () => {
  const [search] = useSearchParams<{
    source?: string;
    database?: string;
    schema?: string;
    table?: string;
    column?: string;
  }>();
  const [found, { refetch }] = createResource(() => asked(search), load);
  const [me] = createResource(who);
  const [bi] = createResource(biOpens);
  // Each dataset's source's dashboard (decision 0116), once ready and for whoever may open it.
  const [boards] = createResource(sourceDashboardsChanged, () =>
    sourceDashboards().catch(() => []),
  );
  const reading = () => {
    const f = found();
    return f?.table ? f.datasets.filter((d) => f.table!.datasets.includes(d.name)) : [];
  };
  return (
    <section class="feature qd-page">
      <DeleteHost />
      <header class="qd-head">
        <div>
          <h1 class="qd-mono">
            {search.schema}.{search.table}
          </h1>
          <p class="qd-hint">
            {search.source
              ? t("quality:explorer.props.inSource", { source: search.source })
              : t("quality:explorer.props.inLake")}
          </p>
        </div>
      </header>
      <LoadFailed when={found.error} />
      <Show when={found()}>
        {(f) => <Unread found={!!f().table} hidden={f().hidden} source={search.source} />}
      </Show>
      <Show when={found()?.table}>
        {(table) => (
          <div class="card">
            <Show
              when={reading().length}
              fallback={<p class="qd-hint">{t("quality:explorer.props.noDataset")}</p>}
            >
              <For each={reading()}>
                {(dataset) => (
                  <>
                    <DatasetProperties
                      dataset={dataset}
                      table={table()}
                      source={found()?.source}
                      manages={may(me(), "quality:ManageDatasets")}
                      edits={may(me(), "quality:EditRules")}
                      approves={
                        may(me(), "quality:ApproveRules") && may(me(), "quality:ManageDatasets")
                      }
                      bi={bi()}
                      board={boardLink(boards(), bi(), dataset)}
                      datasets={found()?.datasets}
                      onChanged={() => void refetch()}
                    />
                    <DatasetColumnsTable table={table()} dataset={dataset} column={search.column} />
                  </>
                )}
              </For>
            </Show>
            <Show when={!reading().length}>
              <ul class="qd-table-list">
                <For each={table().columns}>
                  {(c) => (
                    <li classList={{ "qd-row--chosen": same(search.column, c.name) }}>
                      <span class="qd-mono">{c.name}</span>{" "}
                      <small class="qd-hint">{c.data_type}</small>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
          </div>
        )}
      </Show>
    </section>
  );
};
