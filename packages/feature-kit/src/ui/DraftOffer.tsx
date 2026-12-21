import { Show, type Component } from "solid-js";
import History from "lucide-solid/icons/rotate-ccw-clock";
import type { DraftHandle } from "../useDraft";
import { t } from "./i18n";

/**
 * The offer of a form's kept draft (`useDraft`): what the person was
 * editing when the session ended, to recover or discard. Shown only while
 * there is one; never restores by itself.
 */
export const DraftOffer: Component<{ draft: DraftHandle }> = (props) => (
  <Show when={props.draft.offered()}>
    {(found) => (
      <div class="fk-draft" role="status">
        <History size={18} class="fk-draft__icon" />
        <div class="fk-draft__text">
          <strong>{t("kit:draft.title")}</strong>
          <span>
            {t("kit:draft.savedAt", {
              when: new Date(found().updated_at * 1000).toLocaleString(),
            })}
          </span>
        </div>
        <div class="fk-draft__actions">
          <button type="button" class="fk-btn fk-btn--sm" onClick={() => props.draft.discard()}>
            {t("kit:draft.discard")}
          </button>
          <button
            type="button"
            class="fk-btn fk-btn--sm fk-btn--primary"
            onClick={() => props.draft.recover()}
          >
            {t("kit:draft.recover")}
          </button>
        </div>
      </div>
    )}
  </Show>
);
