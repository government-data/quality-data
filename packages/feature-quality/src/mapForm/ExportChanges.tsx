import { createResource, createSignal, For, Show, type Component } from "solid-js";
import { toast } from "@knime-orchestador/feature-kit/ui";
import { t } from "../i18n";
import { exportApi, type ExportDataset } from "./exportApi";
import { refusal } from "./refusal";

/** One dataset's changed files, by repository path. */
const Files: Component<{ d: ExportDataset }> = (props) => (
  <ul class="qd-plain-list">
    <For each={props.d.files}>
      {(f) => (
        <li>
          <span class="qd-mono">{f.path}</span>{" "}
          <span class="qd-badge">{t(`quality:mapForm.export.change.${f.change}`)}</span>
        </li>
      )}
    </For>
  </ul>
);

/**
 * "Cambios por exportar" beside a mapped dataset's form (decision 0111,
 * point 6): shown when the dataset came from the applied configuration
 * release and changed here since; exports it, or every dataset the person
 * may export, as a `.zip` for the entity's repository. `version` is the
 * form's commit: a save reads the list again.
 */
export const ExportChanges: Component<{ dataset: string; version: string }> = (props) => {
  const [list, { refetch }] = createResource(() => props.version, exportApi.changes);
  const [busy, setBusy] = createSignal(false);
  const mine = () => list()?.datasets.find((d) => d.dataset === props.dataset);
  const exportable = () => (list()?.datasets ?? []).filter((d) => d.may_export);
  const run = async (datasets: string[]) => {
    setBusy(true);
    try {
      await exportApi.download(datasets);
      toast("success", t("quality:mapForm.export.done", { count: datasets.length }));
      await refetch();
    } catch (err) {
      toast("error", refusal(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Show when={mine()}>
      {(d) => (
        <section class="qd-export" aria-label={t("quality:mapForm.export.title")}>
          <h3>{t("quality:mapForm.export.title")}</h3>
          <p class="qd-hint">
            {t("quality:mapForm.export.hint", { release: list()?.release ?? "" })}
          </p>
          <Show when={d().exported}>
            <p class="qd-hint">
              {t("quality:mapForm.export.pending", {
                at: d().last_export?.at ?? "",
              })}
            </p>
          </Show>
          <Files d={d()} />
          <Show when={d().may_export}>
            <div class="qd-actions-inline qd-end">
              <button
                type="button"
                class="fk-btn fk-btn--small"
                disabled={busy()}
                onClick={() => void run([props.dataset])}
              >
                {t("quality:mapForm.export.one")}
              </button>
              <Show when={exportable().length > 1}>
                <button
                  type="button"
                  class="fk-btn fk-btn--small"
                  disabled={busy()}
                  onClick={() => void run(exportable().map((x) => x.dataset))}
                >
                  {t("quality:mapForm.export.all", { count: exportable().length })}
                </button>
              </Show>
            </div>
          </Show>
        </section>
      )}
    </Show>
  );
};
