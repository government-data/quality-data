import { createSignal, Show, type Component } from "solid-js";
import { ConfirmDialog, Modal } from "@knime-orchestador/feature-kit/ui";
import { sourcesApi, type SourceView } from "./api";
import { t } from "./i18n";
import { notify, warn } from "./Notify";
import { deletedText, deleteRefusal } from "./sources";

/**
 * Deleting a source: a database's after a confirmation (its credentials
 * go); a files source's (decision 0114) with what goes said and its name
 * typed again, since its landed files, layouts and lake objects go too.
 * Refused while a dataset reads it.
 */
export const SourceDelete: Component<{
  source: SourceView;
  onClose: () => void;
  onDone: () => void;
}> = (props) => {
  const remove = async (confirm?: string) => {
    const name = props.source.name;
    try {
      const out = await sourcesApi.remove(name, confirm);
      notify(deletedText(name, out ?? undefined));
      props.onDone();
    } catch (err) {
      warn(deleteRefusal(err));
    } finally {
      props.onClose();
    }
  };
  return (
    <Show
      when={props.source.driver === "files"}
      fallback={
        <ConfirmDialog
          open
          title={t("quality:sources.deleteTitle", { name: props.source.name })}
          message={t("quality:sources.deleteBody")}
          onCancel={props.onClose}
          onConfirm={() => void remove()}
        />
      }
    >
      <FilesSourceDelete name={props.source.name} onClose={props.onClose} onDelete={remove} />
    </Show>
  );
};

/** A files source's deletion: what goes, its name typed again. */
const FilesSourceDelete: Component<{
  name: string;
  onClose: () => void;
  onDelete: (confirm: string) => Promise<void>;
}> = (props) => {
  const [typed, setTyped] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const run = async () => {
    setBusy(true);
    await props.onDelete(typed());
    setBusy(false);
  };
  return (
    <Modal
      open
      title={t("quality:sources.deleteTitle", { name: props.name })}
      onClose={props.onClose}
    >
      <form
        class="qd-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (typed() === props.name) void run();
        }}
      >
        <p>
          <code class="qd-delete-name">{props.name}</code>
        </p>
        <p>{t("quality:sources.filesDeleteBody")}</p>
        <p class="qd-hint">{t("quality:sources.filesDeleteLake")}</p>
        <p class="qd-error">{t("quality:delete.undone")}</p>
        <label class="qd-field">
          <span>
            {t("quality:delete.type")} <code class="qd-delete-name">{props.name}</code>
          </span>
          <input
            class="qd-mono"
            autocomplete="off"
            spellcheck={false}
            value={typed()}
            onInput={(e) => setTyped(e.currentTarget.value)}
          />
        </label>
        <div class="qd-actions">
          <button type="button" class="fk-btn" onClick={props.onClose}>
            {t("quality:common.cancel")}
          </button>
          <button
            type="submit"
            class="fk-btn fk-btn--danger"
            disabled={busy() || typed() !== props.name}
          >
            {t("quality:delete.confirm")}
          </button>
        </div>
      </form>
    </Modal>
  );
};
