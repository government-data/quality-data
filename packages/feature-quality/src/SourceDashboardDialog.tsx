import { createResource, createSignal, Show, type Component } from "solid-js";
import { Modal } from "@knime-orchestador/feature-kit/ui";
import { opensBi, sourceDashboard } from "./biLink";
import { t } from "./i18n";
import { LoadFailed, notify, warn } from "./Notify";
import { sourceDashboardApi } from "./sourceDashboardApi";

/**
 * A source's quality dashboard (decision 0116): the check, changed by
 * whoever manages the source, and, once on, the link to it in BI.
 */
export const SourceDashboardDialog: Component<{ source: string; onClose: () => void }> = (
  props,
) => {
  const [view, { mutate }] = createResource(() => props.source, sourceDashboardApi.view);
  const [bi] = createResource(opensBi);
  const [busy, setBusy] = createSignal(false);
  const toggle = async (shown: boolean) => {
    setBusy(true);
    try {
      await sourceDashboardApi.save(props.source, shown);
      const v = view();
      if (v) mutate({ ...v, shown });
      notify(t(shown ? "quality:sourceDashboard.savedOn" : "quality:sourceDashboard.savedOff"));
    } catch {
      warn(t("quality:common.saveError"));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal
      open
      title={t("quality:sourceDashboard.title", { source: props.source })}
      onClose={props.onClose}
    >
      <LoadFailed when={view.error} />
      <Show when={view()}>
        {(v) => (
          <div class="qd-form">
            <p class="qd-hint">{t("quality:sourceDashboard.intro", { title: v().title })}</p>
            <label class="qd-check">
              <input
                type="checkbox"
                checked={v().shown}
                disabled={!v().manages || busy()}
                onChange={(e) => void toggle(e.currentTarget.checked)}
              />
              {t("quality:sourceDashboard.check")}
            </label>
            <Show when={!v().manages}>
              <p class="qd-hint">{t("quality:sourceDashboard.readOnly")}</p>
            </Show>
            <Show when={v().shown}>
              <p class="qd-hint">
                {t("quality:sourceDashboard.when")}{" "}
                <Show when={bi()}>
                  <a class="qd-link" href={sourceDashboard(props.source, bi())}>
                    {t("quality:sourceDashboard.open")}
                  </a>
                </Show>
              </p>
            </Show>
          </div>
        )}
      </Show>
    </Modal>
  );
};
