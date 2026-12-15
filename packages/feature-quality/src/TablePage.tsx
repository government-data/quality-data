import "./quality.css";
import { createResource, createSignal, For, Show, type Component, type JSX } from "solid-js";
import { LoadDialog } from "./LoadDialog";
import { loadText } from "./loadText";
import { A, useSearchParams } from "@solidjs/router";
import {
  lakeApi,
  may,
  QualityError,
  rulesApi,
  sourcesApi,
  type DatasetOut,
  type ListingView,
  type SourceView,
} from "./api";
import { qualityDashboard } from "./biLink";
import {
  columnsOf,
  databaseOf,
  findTable,
  fullName,
  readersIn,
  lakeTables,
  sourceSchemas,
  withDatasets,
  type TableNode,
} from "./explorer";
import { allSchedules, biOpens, ruled, rulesOf, who } from "./explorerCache";
import { describeCron } from "./schedules";
import { t } from "./i18n";
import { LoadFailed } from "./Notify";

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
                </td>
              </tr>
            )}
          </For>
        </tbody>
      </table>
    </div>
  );
};

/** A dotted name with a line break allowed after each dot, so a long one wraps between its parts. */
const Dotted: Component<{ name: string }> = (props) => (
  <span class="qd-mono">
    <For each={props.name.split(".")}>
      {(part, i) => (
        <>
          {i() > 0 && (
            <>
              .<wbr />
            </>
          )}
          {part}
        </>
      )}
    </For>
  </span>
);

/** One line of a properties card: its name and value. */
const Prop: Component<{ name: string; children: JSX.Element }> = (props) => (
  <div class="qd-prop">
    <dt>{props.name}</dt>
    <dd>{props.children}</dd>
  </div>
);

/** A dataset's load, changed here by whoever may manage it (decision 0109). */
const LoadProp: Component<{
  dataset: DatasetOut;
  source?: SourceView;
  manages?: boolean;
  onChanged?: () => void;
}> = (props) => {
  const [editing, setEditing] = createSignal(false);
  return (
    <Prop name={t("quality:explorer.props.load")}>
      {loadText(props.dataset.load)}
      <Show when={props.dataset.load.version}>
        {(column) => <small class="qd-hint"> · {column()}</small>}
      </Show>
      <Show when={props.dataset.load.reload}>
        {(every) => (
          <small class="qd-hint">
            {" · "}
            {t(`quality:explorer.props.reload.${every()}`)}
          </small>
        )}
      </Show>
      <Show when={props.manages}>
        {" "}
        <button type="button" class="fk-btn fk-btn--sm" onClick={() => setEditing(true)}>
          {t("quality:loadDialog.change")}
        </button>
      </Show>
      <Show when={editing()}>
        <LoadDialog
          dataset={props.dataset}
          driver={props.source?.driver}
          onClose={() => setEditing(false)}
          onSaved={() => props.onChanged?.()}
        />
      </Show>
    </Prop>
  );
};

/** A dataset's tables in the lake: its bronze and, once derived, its silver. */
const LakeTables: Component<{ dataset: DatasetOut }> = (props) => (
  <section>
    <h3>{t("quality:explorer.props.lake")}</h3>
    <dl>
      <Prop name="bronze">
        <Dotted
          name={`${props.dataset.name}_bronze.${props.dataset.bronze ?? props.dataset.name}`}
        />
      </Prop>
      <Show when={props.dataset.silver}>
        {(silver) => (
          <Prop name="silver">
            <Dotted name={`${props.dataset.name}_silver.${silver()}`} />
          </Prop>
        )}
      </Show>
    </dl>
  </section>
);

/**
 * A dataset's properties (decision 0108): where it comes from (its source,
 * the server its administrator wrote, the table by its full name and its
 * columns), its ETL (when it is cut, the window it reads, its last run) and
 * its tables in the lake.
 */
const DatasetProperties: Component<{
  dataset: DatasetOut;
  table: TableNode;
  source?: SourceView;
  /** Whoever may manage the dataset changes its load here. */
  manages?: boolean;
  onChanged?: () => void;
}> = (props) => {
  const [schedules] = createResource(allSchedules);
  const cuts = () =>
    (schedules() ?? []).filter((s) => s.dataset === props.dataset.name && s.fires === "cut");
  const from = () => props.dataset.from;
  const database = () =>
    from()?.database ?? (props.source ? databaseOf(props.source.fields) : undefined);
  return (
    <div class="qd-props">
      <section>
        <h3>{t("quality:explorer.props.origin")}</h3>
        <dl>
          <Prop name={t("quality:explorer.props.source")}>
            <span class="qd-mono">{from()?.source ?? "—"}</span>
            <Show when={props.source}>{(s) => <small class="qd-hint"> {s().driver}</small>}</Show>
          </Prop>
          <Prop name={t("quality:explorer.props.server")}>
            <span class="qd-mono">{props.source?.fields.host || "—"}</span>
          </Prop>
          <Prop name={t("quality:explorer.props.table")}>
            <Dotted
              name={fullName(
                // As the mapping names it (the listing has Trino's lower case).
                {
                  schema: from()?.schema ?? props.table.schema,
                  name: from()?.table ?? props.table.name,
                },
                database(),
              )}
            />
          </Prop>
          <Prop name={t("quality:explorer.props.columns")}>{columnCount(props.table)}</Prop>
        </dl>
      </section>
      <section>
        <h3>{t("quality:explorer.props.etl")}</h3>
        <dl>
          <Prop name={t("quality:explorer.props.schedule")}>
            <Show when={cuts().length} fallback="—">
              <For each={cuts()}>
                {(c, i) => (
                  <>
                    {i() > 0 && ", "}
                    {describeCron(c.cron)} <small class="qd-hint">({c.timezone})</small>
                  </>
                )}
              </For>
            </Show>
          </Prop>
          <Prop name={t("quality:explorer.props.window")}>
            {props.dataset.window_days
              ? t("quality:explorer.props.days", { days: props.dataset.window_days })
              : t("quality:explorer.props.wholeTable")}
          </Prop>
          <LoadProp
            dataset={props.dataset}
            source={props.source}
            manages={props.manages}
            onChanged={props.onChanged}
          />
          <Prop name={t("quality:explorer.props.lastRun")}>
            {props.dataset.last_cut ?? t("quality:explorer.props.noRun")}
            <Show when={props.dataset.last_cut && props.dataset.last_server}>
              {(server) => <small class="qd-hint"> · {server()}</small>}
            </Show>
          </Prop>
        </dl>
      </section>
      <LakeTables dataset={props.dataset} />
    </div>
  );
};

/** How many columns the table has; unknown when its source was not read. */
const columnCount = (table: TableNode) => (table.unknown ? "—" : table.columns.length);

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

/**
 * A table's properties (decisions 0043 and 0108), chosen in the explorer
 * without a file: where it is, the datasets that read it with where each
 * comes from, its ETL and its lake tables, and its columns with their
 * types, fields, marks and the rules that read them; a column asked for
 * (`?column=`) marked. Each dataset links to its dashboard in BI (decision
 * 0103) for whoever may view results and open BI.
 */
export const TablePage: Component = () => {
  const [search] = useSearchParams<{
    source?: string;
    database?: string;
    schema?: string;
    table?: string;
    column?: string;
  }>();
  const [found, { refetch }] = createResource(
    () => ({
      source: search.source,
      database: search.database,
      schema: search.schema ?? "",
      table: search.table ?? "",
    }),
    load,
  );
  const [me] = createResource(who);
  const [bi] = createResource(biOpens);
  // The BI module's id, for whoever may see results and open BI.
  const dashboards = () => (may(me(), "quality:ViewResults") ? bi() : undefined);
  const reading = () => {
    const f = found();
    return f?.table ? f.datasets.filter((d) => f.table!.datasets.includes(d.name)) : [];
  };
  return (
    <section class="feature qd-page">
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
                    <h2>
                      {t("quality:explorer.dataset", { name: dataset.name })}
                      <Show when={dashboards()}>
                        {(app) => (
                          <>
                            {" "}
                            <A class="qd-link" href={qualityDashboard(dataset.name, app())}>
                              <small>{t("quality:explorer.dashboard")}</small>
                            </A>
                          </>
                        )}
                      </Show>
                    </h2>
                    <DatasetProperties
                      dataset={dataset}
                      table={table()}
                      source={found()?.source}
                      manages={may(me(), "quality:ManageDatasets")}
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
