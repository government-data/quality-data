import { createResource, createSignal, For, Show, type Component, type JSX } from "solid-js";
import { useSearchParams } from "@solidjs/router";
import { LoadDialog } from "./LoadDialog";
import { loadText } from "./loadText";
import { type DatasetOut, type SourceView } from "./api";
import { DatasetHead, type DatasetProps } from "./DatasetHead";
import { databaseOf, fullName, type TableNode } from "./explorer";
import { allSchedules } from "./explorerCache";
import { describeCron } from "./schedules";
import { t } from "./i18n";
import { OwnerCodesProp } from "./OwnerCodesProp";
import { OwnersDashboardProp } from "./OwnersDashboardProp";
import { ownersDashboardApi } from "./ownersDashboardApi";
import { TableDashboardProp } from "./TableDashboardProp";
import { Tabs } from "./Tabs";
import { Prop, PropsTable } from "./PropsTable";
import { DerivedFields } from "./mapForm/DerivedFields";
import { RelationsPanel } from "./RelationsPanel";
import { hasRelations, relationsApi } from "./relationsApi";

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

/** How many columns the table has; unknown when its source was not read. */
const columnCount = (table: TableNode) => (table.unknown ? "—" : table.columns.length);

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

/**
 * Where the dataset comes from: its source, the server, the table by its
 * full name, its columns, and its check in its source's quality dashboard.
 */
const OriginPanel: Component<DatasetProps> = (props) => {
  const from = () => props.dataset.from;
  const database = () =>
    from()?.database ?? (props.source ? databaseOf(props.source.fields) : undefined);
  return (
    <PropsTable label={t("quality:explorer.props.origin")}>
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
      <Show when={from()?.source}>
        <TableDashboardProp dataset={props.dataset.name} />
      </Show>
      <OwnerCodesProp dataset={props.dataset.name} />
    </PropsTable>
  );
};

/** Its ETL: when it is cut, the window it reads, how it loads and its last run. */
const LoadPanel: Component<DatasetProps> = (props) => {
  const [schedules] = createResource(allSchedules);
  const cuts = () =>
    (schedules() ?? []).filter((s) => s.dataset === props.dataset.name && s.fires === "cut");
  return (
    <PropsTable label={t("quality:explorer.props.loadTab")}>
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
          ? t("quality:explorer.props.days", {
              days: props.dataset.window_days,
              count: props.dataset.window_days,
            })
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
    </PropsTable>
  );
};

/** Its tables in the lake: its bronze and, once derived, its silver. */
const LakePanel: Component<{ dataset: DatasetOut }> = (props) => (
  <PropsTable label={t("quality:explorer.props.lake")}>
    <Prop name="bronze">
      <Dotted name={`${props.dataset.name}_bronze.${props.dataset.bronze ?? props.dataset.name}`} />
    </Prop>
    <Show when={props.dataset.silver}>
      {(silver) => (
        <Prop name="silver">
          <Dotted name={`${props.dataset.name}_silver.${silver()}`} />
        </Prop>
      )}
    </Show>
  </PropsTable>
);

const TAB_IDS = ["origin", "load", "derived", "relations", "owners", "lake"] as const;
type TabId = (typeof TAB_IDS)[number];

/**
 * A dataset's properties (decision 0108) in tabs: where it comes from, its
 * load and schedule, its relations to other tables (its rules' references
 * and the tables reading it), its link to the owners' dashboard (0112) and
 * its tables in the lake; its derived fields for whoever manages it. The tab chosen is kept in the address (`?tab=`);
 * the relations' and owners' tabs only when they have something to show,
 * for whoever may read the table's rules.
 */
export const DatasetProperties: Component<DatasetProps> = (props) => {
  const [search, setSearch] = useSearchParams<{ tab?: string }>();
  const [owners, { refetch }] = createResource(() => props.dataset.name, ownersDashboardApi.read);
  const [relations, relationsAgain] = createResource(() => props.dataset.name, relationsApi.read);
  const relationsInfo = () => {
    const info = relations.error ? undefined : relations();
    return hasRelations(info) ? info : undefined;
  };
  // A refusal (no access to the table's rules), or a table whose rules do not
  // read the owners' directory (decision 0112, as built), leaves the tab out.
  const ownersInfo = () => {
    const info = owners.error ? undefined : owners();
    return info?.available ? info : undefined;
  };
  const labels: Record<TabId, string> = {
    origin: "quality:explorer.props.origin",
    load: "quality:explorer.props.loadTab",
    derived: "quality:explorer.props.derived",
    relations: "quality:relations.title",
    owners: "quality:ownersDashboard.title",
    lake: "quality:explorer.props.lake",
  };
  const shown = () =>
    TAB_IDS.filter(
      (id) =>
        (id !== "owners" || !!ownersInfo()) &&
        (id !== "relations" || !!relationsInfo()) &&
        (id !== "derived" || !!props.manages),
    );
  const current = (): TabId => {
    const asked = search.tab as TabId | undefined;
    return asked && shown().includes(asked) ? asked : "origin";
  };
  const prefix = () => `qd-props-${props.dataset.name}`;
  const Panel: Component<{ id: TabId; children: JSX.Element }> = (p) => (
    <Show when={current() === p.id}>
      <div
        class="qd-props-panel"
        role="tabpanel"
        id={`${prefix()}-panel-${p.id}`}
        aria-labelledby={`${prefix()}-tab-${p.id}`}
        tabindex="0"
      >
        {p.children}
      </div>
    </Show>
  );
  return (
    <div class="qd-props">
      <DatasetHead {...props} />
      <Tabs
        idPrefix={prefix()}
        tabs={shown().map((id) => ({ id, label: t(labels[id]) }))}
        current={current()}
        onChoose={(id) => setSearch({ tab: id === "origin" ? undefined : id }, { replace: true })}
      />
      <Panel id="origin">
        <OriginPanel {...props} />
      </Panel>
      <Panel id="load">
        <LoadPanel {...props} />
      </Panel>
      <Panel id="derived">
        <DerivedFields dataset={props.dataset.name} onSaved={props.onChanged} />
      </Panel>
      <Panel id="relations">
        <Show when={relationsInfo()}>
          {(r) => (
            <RelationsPanel
              dataset={props.dataset.name}
              relations={r()}
              owners={ownersInfo()?.link?.reference}
              datasets={props.datasets}
            />
          )}
        </Show>
      </Panel>
      <Panel id="owners">
        <Show when={ownersInfo()}>
          {(info) => (
            <OwnersDashboardProp
              dataset={props.dataset.name}
              info={info()}
              onChanged={() => {
                void refetch();
                void relationsAgain.refetch();
              }}
              edits={props.edits}
              approves={props.approves}
              bi={props.bi}
            />
          )}
        </Show>
      </Panel>
      <Panel id="lake">
        <LakePanel dataset={props.dataset} />
      </Panel>
    </div>
  );
};
