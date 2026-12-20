import { Match, Switch, type Component } from "solid-js";
import { Modal } from "@knime-orchestador/feature-kit/ui";
import { t } from "../i18n";
import { KeptNotice } from "../KeptNotice";
import { closeForm, open } from "./host";
import { MapFormEditor } from "./MapFormEditor";
import { NewTableForm } from "./NewTableForm";

/** The map form open in the app, if any (decision 0111): a new table's or a mapped dataset's. */
export const MapFormHost: Component = () => (
  <Switch>
    <Match when={open() && "new" in open()! && open()}>
      {(o) => {
        const table = () => (o() as { new: import("./host").NewTable }).new;
        return (
          <Modal
            open
            size="wide"
            title={t("quality:mapForm.titleNew", {
              table: table().table,
              dataset: table().dataset,
            })}
            onClose={closeForm}
          >
            <KeptNotice dataset={table().dataset} onRestored={closeForm} />
            <NewTableForm table={table()} onClose={closeForm} />
          </Modal>
        );
      }}
    </Match>
    <Match when={open() && "dataset" in open()! && open()}>
      {(o) => {
        const dataset = () => (o() as { dataset: string }).dataset;
        return (
          <Modal
            open
            size="wide"
            title={t("quality:mapForm.titleEdit", { dataset: dataset() })}
            onClose={closeForm}
          >
            <MapFormEditor dataset={dataset()} />
          </Modal>
        );
      }}
    </Match>
  </Switch>
);
