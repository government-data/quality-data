import { type Component } from "solid-js";
import { Modal } from "@knime-orchestador/feature-kit/ui";
import { t } from "./i18n";
import { SourceDashboardControl } from "./SourceDashboardControl";

/**
 * A source's quality dashboard (decision 0116), from its menu in the
 * tree: its state, its switch for whoever manages the source, and, once
 * ready, the link to it in BI.
 */
export const SourceDashboardDialog: Component<{ source: string; onClose: () => void }> = (
  props,
) => (
  <Modal
    open
    title={t("quality:sourceDashboard.title", { source: props.source })}
    onClose={props.onClose}
  >
    <div class="qd-form">
      <SourceDashboardControl source={props.source} />
    </div>
  </Modal>
);
