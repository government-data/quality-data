import { createResource, createSignal, For, Show, type Component } from "solid-js";
import { toast } from "@knime-orchestador/feature-kit/ui";
import { t } from "../i18n";
import { exportApi } from "./exportApi";
import { refusal } from "./refusal";

/**
 * "Cambios por exportar" on a source's loads page (decision 0115): shown
 * when the source came from the applied configuration release and its
 * `monitoring:` changed here since; exports the release's
 * `catalog/sources/<s>.yaml` with that section written again. `version`
 * changes when the settings are saved: the list is read again.
 */
export const ExportSourceChanges: Component<{ source: string; version: unknown }> = (props) => {
  const [list, { refetch }] = createResource(() => props.version, exportApi.changes);
  const [busy, setBusy] = createSignal(false);
  const mine = () => list()?.sources?.find((s) => s.source === props.source);
  const run = async () => {
    setBusy(true);
    try {
      await exportApi.download([], [props.source]);
      toast("success", t("quality:loads.export.done"));
      await refetch();
    } catch (err) {
      toast("error", refusal(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Show when={mine()}>
      {(s) => (
        <section class="card qd-export" aria-label={t("quality:mapForm.export.title")}>
          <h3>{t("quality:mapForm.export.title")}</h3>
          <p class="qd-hint">
            {t("quality:loads.export.hint", { release: list()?.release ?? "" })}
          </p>
          <Show when={s().exported}>
            <p class="qd-hint">
              {t("quality:mapForm.export.pending", { at: s().last_export?.at ?? "" })}
            </p>
          </Show>
          <ul class="qd-plain-list">
            <For each={s().files}>
              {(f) => (
                <li>
                  <span class="qd-mono">{f.path}</span>{" "}
                  <span class="qd-badge">{t(`quality:mapForm.export.change.${f.change}`)}</span>
                </li>
              )}
            </For>
          </ul>
          <Show when={s().may_export}>
            <div class="qd-actions-inline qd-end">
              <button
                type="button"
                class="fk-btn fk-btn--small"
                disabled={busy()}
                onClick={() => void run()}
              >
                {t("quality:mapForm.export.one")}
              </button>
            </div>
          </Show>
        </section>
      )}
    </Show>
  );
};
