import { createSignal, type Component } from "solid-js";
import { ConfirmDialog } from "@knime-orchestador/feature-kit/ui";
import { sourcesApi, type SourceView } from "./api";
import { t } from "./i18n";
import { notify } from "./Notify";
import { deletedText, deleteRefusal } from "./sources";

/**
 * Deleting a source: a database's after a confirmation (its credentials
 * go); a files source's (decision 0114) with what goes said and its name
 * typed again, since its landed files, layouts and lake objects go too.
 * Refused while a dataset reads it: the refusal is said in the dialog.
 */
export const SourceDelete: Component<{
  source: SourceView;
  onClose: () => void;
  onDone: () => void;
}> = (props) => {
  const files = () => props.source.driver === "files";
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string>();
  const remove = async (confirm?: string) => {
    const name = props.source.name;
    setBusy(true);
    setError(undefined);
    try {
      const out = await sourcesApi.remove(name, confirm);
      notify(deletedText(name, out ?? undefined));
      props.onDone();
      props.onClose();
    } catch (err) {
      setError(deleteRefusal(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <ConfirmDialog
      open
      title={t("quality:sources.deleteTitle", { name: props.source.name })}
      message={files() ? t("quality:sources.filesDeleteBody") : t("quality:sources.deleteBody")}
      details={files() ? [t("quality:sources.filesDeleteLake"), t("quality:delete.undone")] : []}
      cancelLabel={t("quality:common.cancel")}
      typeToConfirm={files() ? props.source.name : undefined}
      pending={busy()}
      error={error()}
      onCancel={props.onClose}
      onConfirm={(typed) => void remove(typed)}
    />
  );
};
