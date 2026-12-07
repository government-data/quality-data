import { createSignal, type Component } from "solid-js";
import { Modal } from "@knime-orchestador/feature-kit/ui";
import { refused } from "./CampaignForm";
import { campaignsApi } from "./campaignsApi";
import { t } from "./i18n";
import { notify } from "./Notify";

/** The longest reason the API takes. */
export const REASON_MAX = 500;

/**
 * Withdrawing an approved campaign: what it does said first, a reason
 * written (kept with the campaign); _Retirar_ only with one. The API
 * checks who may and audits it.
 */
export const CampaignWithdraw: Component<{
  id: string;
  name: string;
  onCancel: () => void;
  /** Withdrawn: the campaign reads again. */
  onDone: () => void;
}> = (props) => {
  const [reason, setReason] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const ready = () => reason().trim().length > 0 && reason().trim().length <= REASON_MAX;
  const run = async () => {
    setBusy(true);
    try {
      await campaignsApi.withdraw(props.id, reason().trim());
      notify(t("quality:campaigns.withdrawn"));
      props.onDone();
    } catch (err) {
      refused(err);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal open title={t("quality:campaigns.withdrawTitle")} onClose={props.onCancel}>
      <form
        class="qd-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (ready()) void run();
        }}
      >
        <p>{t("quality:campaigns.withdrawText", { name: props.name })}</p>
        <label class="qd-field">
          <span>{t("quality:campaigns.withdrawReason")}</span>
          <textarea
            rows={3}
            maxLength={REASON_MAX}
            value={reason()}
            onInput={(e) => setReason(e.currentTarget.value)}
          />
        </label>
        <div class="qd-actions">
          <button type="button" class="fk-btn" onClick={() => props.onCancel()}>
            {t("quality:common.cancel")}
          </button>
          <button type="submit" class="fk-btn fk-btn--danger" disabled={busy() || !ready()}>
            {t("quality:campaigns.withdraw")}
          </button>
        </div>
      </form>
    </Modal>
  );
};
