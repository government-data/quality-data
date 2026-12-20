import { Show, type Component } from "solid-js";
import { A } from "@solidjs/router";
import { type DatasetOut, type SourceView } from "./api";
import { qualityDashboard } from "./biLink";
import { type TableNode } from "./explorer";
import { t } from "./i18n";
import { openEditor } from "./mapForm/host";
import { EditConnection } from "./EditConnection";
import { openDelete } from "./DeleteDialog";

/** What a dataset's properties are told: the dataset, its table and source, and who looks. */
export type DatasetProps = {
  dataset: DatasetOut;
  table: TableNode;
  source?: SourceView;
  /** Whoever may manage the dataset changes its load here. */
  manages?: boolean;
  /** Whoever may edit its rules links it to the owners' dashboard; approvers at once. */
  edits?: boolean;
  /** Approves rules and manages datasets: links at once, deletes the table. */
  approves?: boolean;
  /** The BI module's id, for the owners' dashboard's link. */
  bi?: string;
  /** The BI module's id for whoever may view results: the dataset's dashboard. */
  dashboards?: string;
  /** The datasets the person may open, for the relations' links. */
  datasets?: DatasetOut[];
  onChanged?: () => void;
};

/** The table's actions, always in sight beside its title: connection, mapping, deletion. */
const DatasetActions: Component<DatasetProps> = (props) => (
  <div class="qd-actions-inline">
    <Show when={props.source}>
      {(s) => <EditConnection source={s()} onChanged={props.onChanged} />}
    </Show>
    <button
      type="button"
      class="fk-btn fk-btn--small"
      title={t("quality:mapForm.editMappingHint")}
      onClick={() => openEditor(props.dataset.name)}
    >
      {t("quality:mapForm.editMapping")}
    </button>
    <Show when={props.approves}>
      <button
        type="button"
        class="fk-btn fk-btn--small fk-btn--danger"
        onClick={() => openDelete({ dataset: props.dataset.name }, props.onChanged)}
      >
        {t("quality:delete.datasetAction")}
      </button>
    </Show>
  </div>
);

/** The dataset's title, its dashboard's link and its actions. */
export const DatasetHead: Component<DatasetProps> = (props) => (
  <header class="qd-dataset-head">
    <h2>
      {t("quality:explorer.dataset", { name: props.dataset.name })}
      <Show when={props.dashboards}>
        {(app) => (
          <>
            {" "}
            <A class="qd-link" href={qualityDashboard(props.dataset.name, app())}>
              <small>{t("quality:explorer.dashboard")}</small>
            </A>
          </>
        )}
      </Show>
    </h2>
    <DatasetActions {...props} />
  </header>
);
