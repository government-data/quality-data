import { createSignal, For, onCleanup, Show, type Component } from "solid-js";
import { Modal } from "@knime-orchestador/feature-kit/ui";
import { deleteApi, type DeleteMode, type DeletionOut } from "./api";
import { deleteRefusal, mayDelete, removing } from "./datasetDelete";
import { listingsChanged, mappingsChanged } from "./explorerCache";
import { t } from "./i18n";
import { notify, warn } from "./Notify";

/** How often a deletion under way is asked about, in milliseconds. */
const POLL_MS = 3000;

/** One of the two ways, with what it keeps and what goes. */
const ModeChoice: Component<{
  mode: DeleteMode;
  chosen: DeleteMode;
  onChoose: (m: DeleteMode) => void;
}> = (props) => (
  <label
    class="qd-delete-mode"
    classList={{ "qd-delete-mode--chosen": props.chosen === props.mode }}
  >
    <input
      type="radio"
      name="qd-delete-mode"
      checked={props.chosen === props.mode}
      onChange={() => props.onChoose(props.mode)}
    />
    <span>
      <strong>{t(`quality:delete.mode.${props.mode}.title`)}</strong>{" "}
      <small class="qd-hint">{t(`quality:delete.mode.${props.mode}.why`)}</small>
      <For each={["goes", "stays"]}>
        {(part) => (
          <span class="qd-delete-what">{t(`quality:delete.mode.${props.mode}.${part}`)}</span>
        )}
      </For>
    </span>
  </label>
);

/** «Eliminando…»: the gold rows' removal asked about until it ends. */
const Removing: Component<{ dataset: string; onClose: () => void }> = (props) => {
  const [failed, setFailed] = createSignal(false);
  const timer = setInterval(() => {
    void deleteApi
      .deletion(props.dataset)
      .then((d: DeletionOut | undefined) => {
        if (removing(d)) return;
        clearInterval(timer);
        if (d?.state === "failed") setFailed(true);
        else {
          notify(t("quality:delete.removed", { name: props.dataset }));
          props.onClose();
        }
      })
      .catch(() => undefined);
  }, POLL_MS);
  onCleanup(() => clearInterval(timer));
  return (
    <div class="qd-form">
      <Show
        when={!failed()}
        fallback={
          <p class="qd-error">{t("quality:delete.removeFailed", { name: props.dataset })}</p>
        }
      >
        <p class="qd-delete-removing" aria-live="polite">
          {t("quality:delete.removing", { name: props.dataset })}
        </p>
        <p class="qd-hint">{t("quality:delete.removingHint")}</p>
      </Show>
      <div class="qd-actions">
        <button type="button" class="fk-btn" onClick={props.onClose}>
          {t("quality:common.close")}
        </button>
      </div>
    </div>
  );
};

/**
 * Deleting a mapped table (decision 0113): keeping its metadata, to map it
 * again, or for good, its name typed again; then «Eliminando…» while its
 * gold rows go.
 */
export const DatasetDelete: Component<{
  dataset: string;
  onClose: () => void;
  onDone?: () => void;
}> = (props) => {
  const [mode, setMode] = createSignal<DeleteMode>("keep");
  const [typed, setTyped] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [under, setUnder] = createSignal(false);
  const ready = () => mayDelete(mode(), props.dataset, typed());
  const run = async () => {
    setBusy(true);
    try {
      const out = await deleteApi.dataset(props.dataset, mode(), typed());
      mappingsChanged();
      listingsChanged();
      props.onDone?.();
      if (removing(out)) setUnder(true);
      else {
        notify(t(`quality:delete.doneMode.${mode()}`, { name: props.dataset }));
        props.onClose();
      }
    } catch (err) {
      const r = deleteRefusal(err);
      warn(t(r.key, { name: props.dataset, names: r.names }));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal
      open
      title={t("quality:delete.datasetTitle", { name: props.dataset })}
      onClose={props.onClose}
    >
      <Show when={!under()} fallback={<Removing dataset={props.dataset} onClose={props.onClose} />}>
        <form
          class="qd-form"
          onSubmit={(e) => {
            e.preventDefault();
            if (ready()) void run();
          }}
        >
          <p>{t("quality:delete.choose")}</p>
          <ModeChoice mode="keep" chosen={mode()} onChoose={setMode} />
          <ModeChoice mode="all" chosen={mode()} onChoose={setMode} />
          <Show when={mode() === "all"}>
            <p class="qd-error">{t("quality:delete.undone")}</p>
            <label class="qd-field">
              <span>
                {t("quality:delete.type")} <code class="qd-delete-name">{props.dataset}</code>
              </span>
              <input
                class="qd-mono"
                autocomplete="off"
                spellcheck={false}
                value={typed()}
                onInput={(e) => setTyped(e.currentTarget.value)}
              />
            </label>
          </Show>
          <div class="qd-actions">
            <button type="button" class="fk-btn" onClick={props.onClose}>
              {t("quality:common.cancel")}
            </button>
            <button type="submit" class="fk-btn fk-btn--danger" disabled={busy() || !ready()}>
              {t(`quality:delete.confirmMode.${mode()}`)}
            </button>
          </div>
        </form>
      </Show>
    </Modal>
  );
};
