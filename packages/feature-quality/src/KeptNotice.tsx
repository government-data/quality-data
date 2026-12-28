import { createResource, createSignal, Show, type Component } from "solid-js";
import { deleteApi, type DeletionOut } from "./api";
import { deleteRefusal, restorable } from "./datasetDelete";
import { listingsChanged, mappingsChanged } from "./explorerCache";
import { counted, t } from "./i18n";
import { notify, warn } from "./Notify";

/** The dataset's newest deletion, if it kept metadata; none otherwise or on refusal. */
async function keptOf(dataset: string): Promise<DeletionOut | undefined> {
  const d = await deleteApi.deletion(dataset).catch(() => undefined);
  return restorable(d) ? d : undefined;
}

/**
 * A table mapped again under a name deleted keeping its metadata (decision
 * 0113): said above the map form, with _Restore with its metadata_, which
 * writes its mapping and rules back as they were and opens a first cut.
 */
export const KeptNotice: Component<{ dataset: string; onRestored: () => void }> = (props) => {
  const [kept] = createResource(() => props.dataset, keptOf);
  const [busy, setBusy] = createSignal(false);
  const restore = async () => {
    setBusy(true);
    try {
      await deleteApi.restore(props.dataset);
      notify(t("quality:delete.kept.restored", { name: props.dataset }));
      mappingsChanged();
      listingsChanged();
      props.onRestored();
    } catch (err) {
      const r = deleteRefusal(err);
      warn(t(r.key, { name: props.dataset, names: r.names }));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Show when={kept()}>
      {(k) => (
        <div class="qd-kept-notice" role="note">
          <strong>{t("quality:delete.kept.title")}</strong>
          <p>
            {t("quality:delete.kept.body", {
              name: props.dataset,
              rules: counted("rulesFiles", k().rules_files.length),
              fields: counted("fields", k().fields),
            })}
          </p>
          <div class="qd-end">
            <button
              type="button"
              class="fk-btn fk-btn--primary"
              disabled={busy()}
              onClick={() => void restore()}
            >
              {t("quality:delete.kept.restore")}
            </button>
          </div>
        </div>
      )}
    </Show>
  );
};
