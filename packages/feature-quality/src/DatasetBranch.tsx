import { createEffect, createResource, For, Show, type Component } from "solid-js";
import { A, useNavigate } from "@solidjs/router";
import { lakeApi, may, sourcesApi, type DatasetOut, type ListingView } from "./api";
import { AddRule } from "./AddRule";
import { BranchMark } from "./ColumnHistory";
import { bronzeOf, queryMenu } from "./Console";
import { deleteMenu } from "./DeleteDialog";
import { Branch } from "./Branch";
import {
  boardLink,
  openTop,
  sourceDashboards,
  sourceDashboardsChanged,
} from "./sourceDashboardApi";
import {
  columnsOf,
  datasetTable,
  matches,
  propertiesPath,
  readsWhat,
  type TableNode,
} from "./explorer";
import {
  biOpens,
  datasetPlace,
  pick,
  picked,
  revealed,
  ruled,
  rulesOf,
  who,
} from "./explorerCache";
import { MapTable } from "./MapTable";
import { GLOBAL_FILE } from "./newRule";
import { SplitByField } from "./SplitByField";
import { t } from "./i18n";
import { LoadFailed } from "./Notify";
import { DerivedFields, Info, MarkOf, RuleItem } from "./TreeLeaves";
import { openMenu, type MenuItem } from "./TreeMenu";
import { openRun } from "./RunDialog";
import { RUN_PIPELINE } from "./ruleTest";
import { runCut } from "./runCut";

/** Where a dataset's node is in the tree, and the element it is scrolled to by. */
const anchorOf = (dataset: string) => `qd-dataset-${dataset}`;

/**
 * A dataset's fields against its table's columns and the rules under each;
 * the columns no field reads are offered to map, not listed.
 */
const DatasetColumns: Component<{
  source?: string;
  database?: string;
  table: TableNode;
  dataset: DatasetOut;
  pipelines: boolean;
}> = (props) => {
  const [rules] = createResource(
    () => ({ dataset: props.dataset.name, n: ruled() }),
    (k) => rulesOf(k.dataset),
  );
  const tree = () => columnsOf(props.table, props.dataset, rules());
  const place = () => datasetPlace(props.dataset.name);
  return (
    <>
      <LoadFailed when={rules.error} />
      <li role="treeitem" class="qd-tree-leaf">
        <A
          class="qd-link"
          href={`/quality/rules/${encodeURIComponent(props.dataset.name)}/${GLOBAL_FILE}`}
        >
          ◆ {t("quality:explorer.globalRules")}
        </A>
        <SplitByField dataset={props.dataset.name} />
        <MapTable
          dataset={props.dataset.name}
          columns={tree().columns.filter((c) => !c.fields.length && c.mark !== "gone")}
        />
      </li>
      <For each={tree().columns.filter((c) => c.fields.length)}>
        {(column) => (
          <Show when={column.fields.length}>
            <Branch
              id={`${place()}/${column.name}`}
              class={`qd-tree-column qd-tree--${column.mark}`}
              label={
                <span>
                  <span class="qd-mono">{column.name}</span>{" "}
                  <Info
                    source={props.source}
                    database={props.database}
                    table={props.table}
                    column={column.name}
                  />{" "}
                  <small class="qd-hint">{column.dataType}</small> <MarkOf mark={column.mark} />
                  <Show when={column.gap}>
                    <small class="qd-mark qd-mark--gap">{t("quality:explorer.mark.gap")}</small>
                  </Show>{" "}
                  <AddRule dataset={props.dataset.name} field={column.fields[0]} />
                </span>
              }
            >
              {() => (
                <For
                  each={column.rules}
                  fallback={<li class="qd-hint">{t("quality:explorer.noRules")}</li>}
                >
                  {(rule) => <RuleItem dataset={props.dataset.name} rule={rule} />}
                </For>
              )}
            </Branch>
          </Show>
        )}
      </For>
      <DerivedFields
        id={`${place()}/+derived`}
        dataset={props.dataset.name}
        fields={tree().derived}
      />
    </>
  );
};

/** Its table's listing: its source's, of its database (0108), or the lake's; none if not to be seen. */
const listingOf = ({ from }: DatasetOut): Promise<ListingView | undefined> =>
  (from ? sourcesApi.tables(from.source, from.database ?? undefined) : lakeApi.tables()).catch(
    () => undefined,
  );

/** What a dataset's menu may do, by what the person may. */
export interface DatasetMenuMay {
  pipelines: boolean;
  run: boolean;
  /**
   * Its source's dashboard in BI (decision 0116), when it is ready and the
   * person may open it: «Tablero».
   */
  board?: string;
}

/**
 * A dataset's menu (decision 0049): run it now, its cuts and schedules (in
 * the runs dialog), its source's dashboard in BI when it is on and ready
 * (decision 0116), its rules, the console on its
 * bronze table, and deleting it.
 */
export function datasetMenu(
  dataset: DatasetOut,
  can: DatasetMenuMay,
  go: (path: string) => void,
): MenuItem[] {
  const name = dataset.name;
  return [
    ...(can.run
      ? [{ label: t("quality:cuts.runNow"), run: () => void runCut(name, "block") }]
      : []),
    ...(can.pipelines
      ? [
          { label: t("quality:explorer.cutsMenu"), run: () => openRun(name, "cuts") },
          { label: t("quality:explorer.schedulesMenu"), run: () => openRun(name, "schedules") },
        ]
      : []),
    ...(can.board
      ? [{ label: t("quality:explorer.dashboard"), run: () => openTop(can.board!) }]
      : []),
    // Its table's properties: origin, ETL and lake (decision 0108).
    ...(dataset.from
      ? [
          {
            label: t("quality:explorer.props.open"),
            run: () =>
              go(
                propertiesPath({
                  source: dataset.from!.source,
                  database: dataset.from!.database ?? undefined,
                  schema: dataset.from!.schema ?? "",
                  table: dataset.from!.table,
                }),
              ),
          },
        ]
      : []),
    {
      label: t("quality:explorer.datasetRules", { dataset: name }),
      run: () => go(`/quality/rules?${new URLSearchParams({ dataset: name }).toString()}`),
    },
    ...queryMenu(bronzeOf(dataset)),
    ...deleteMenu({ dataset: name }),
  ];
}

/**
 * A dataset as a node of the lake (decision 0049): named by itself, saying
 * what it reads, marked _no cuts yet_ before its first run, and under it
 * its fields with their rules, its global rules, schedules, cuts and
 * drafts. Marked when opened by a click on its row, or when a source's
 * table links to it: then scrolled to and left closed, as it was.
 */
export const DatasetBranch: Component<{
  dataset: DatasetOut;
  pipelines: boolean;
  /** Under its source's table: what it reads is said by where it is. */
  inPlace?: boolean;
}> = (props) => {
  const navigate = useNavigate();
  const [me] = createResource(who);
  const [bi] = createResource(biOpens);
  const [boards] = createResource(sourceDashboardsChanged, () =>
    sourceDashboards().catch(() => []),
  );
  const can = (): DatasetMenuMay => ({
    pipelines: props.pipelines,
    run: may(me(), RUN_PIPELINE),
    board: boardLink(boards(), bi(), props.dataset),
  });
  // In its source's tree the node is the source's table, by its own name
  // (decision 0108); the dataset's name is in its properties.
  const shown = () => (props.inPlace && props.dataset.from?.table) || props.dataset.name;
  const asked = () => revealed()?.name === props.dataset.name;
  createEffect(() => {
    if (!asked()) return;
    requestAnimationFrame(() =>
      document
        .getElementById(anchorOf(props.dataset.name))
        ?.scrollIntoView({ block: "nearest", behavior: "smooth" }),
    );
  });
  return (
    <Branch
      id={datasetPlace(props.dataset.name)}
      class="qd-tree-table qd-tree-dataset"
      selected={picked() === datasetPlace(props.dataset.name)}
      onPick={(opened) => pick(datasetPlace(props.dataset.name), opened)}
      onMenu={(e) => openMenu(e, datasetMenu(props.dataset, can(), navigate))}
      menuButton
      label={
        <span id={anchorOf(props.dataset.name)}>
          <BranchMark dataset={props.dataset.name} label={props.dataset.name} />
          <A
            class="qd-tree-branch"
            href={`/quality/rules?${new URLSearchParams({ dataset: props.dataset.name }).toString()}`}
            title={t("quality:explorer.datasetRules", { dataset: props.dataset.name })}
            aria-label={t("quality:explorer.datasetRules", { dataset: props.dataset.name })}
            onClick={(e) => e.stopPropagation()}
          >
            ▤
          </A>{" "}
          <span class="qd-mono">◆ {shown()}</span>{" "}
          <Show when={!props.inPlace}>
            <small class="qd-hint">
              {t("quality:explorer.reads", { what: readsWhat(props.dataset) })}
            </small>
          </Show>{" "}
          <Show when={!props.dataset.last_cut}>
            <small class="qd-mark qd-mark--unread">{t("quality:explorer.noCuts")}</small>
          </Show>
        </span>
      }
    >
      {() => {
        const [listing] = createResource(() => props.dataset, listingOf);
        const table = () => datasetTable(props.dataset, listing());
        return (
          <Show when={!listing.loading}>
            <Show when={table().mark === "gone"}>
              <li class="qd-tree-note">
                <MarkOf mark="gone" />
              </li>
            </Show>
            <DatasetColumns
              source={props.dataset.from?.source}
              database={props.dataset.from?.database ?? undefined}
              table={table()}
              dataset={props.dataset}
              pipelines={props.pipelines}
            />
          </Show>
        );
      }}
    </Branch>
  );
};

/** Every dataset, a node of the lake each, those the filter leaves out hidden. */
export const LakeDatasets: Component<{
  datasets: DatasetOut[];
  query: string;
  pipelines: boolean;
}> = (props) => (
  <For each={[...props.datasets].sort((a, b) => a.name.localeCompare(b.name))}>
    {(dataset) => (
      <Show
        when={
          !props.query.trim() ||
          matches(
            props.query,
            dataset.name,
            readsWhat(dataset),
            ...dataset.fields.map((f) => f.field),
          )
        }
      >
        <DatasetBranch dataset={dataset} pipelines={props.pipelines} />
      </Show>
    )}
  </For>
);
