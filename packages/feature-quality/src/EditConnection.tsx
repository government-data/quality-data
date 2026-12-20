import { createResource, createSignal, Show, type Component } from "solid-js";
import { toast } from "@knime-orchestador/feature-kit/ui";
import { may, sourcesApi, type SourceView } from "./api";
import { who } from "./explorerCache";
import { t } from "./i18n";
import { SourceForm } from "./SourceForm";

/**
 * A table's "Editar conexión" (decision 0111, Decided 8): the server and
 * credentials of the source its dataset reads, in the source's own form
 * and under its own permission (`quality:ManageSources`, the API checks
 * it), warned that every dataset reading that source changes with it.
 */
export const EditConnection: Component<{ source: SourceView; onChanged?: () => void }> = (
  props,
) => {
  const [me] = createResource(who);
  const [open, setOpen] = createSignal(false);
  const [drivers] = createResource(() => (open() ? true : undefined), sourcesApi.drivers);
  return (
    <Show when={may(me(), "quality:ManageSources")}>
      <button
        type="button"
        class="fk-btn fk-btn--small"
        title={t("quality:mapForm.editConnectionHint", { source: props.source.name })}
        onClick={() => setOpen(true)}
      >
        {t("quality:mapForm.editConnection")}
      </button>
      <Show when={open() && drivers()}>
        <SourceForm
          drivers={drivers() ?? []}
          editing={props.source}
          notice={t("quality:mapForm.editConnectionHint", { source: props.source.name })}
          onClose={() => setOpen(false)}
          onSaved={(message) => {
            setOpen(false);
            toast("success", message);
            props.onChanged?.();
          }}
        />
      </Show>
    </Show>
  );
};
