import { For, Show, type Component } from "solid-js";
import { t } from "./i18n";
import { act, dismiss, toasts, type ToastKind } from "./toasts";

export { dismiss, toast, type ToastAction, type ToastKind } from "./toasts";

const ICON: Record<ToastKind, string> = {
  success: "✓",
  error: "✕",
  info: "i",
  warning: "!",
};

/** The toasts (toasts.ts), bottom right, each with its action, if any, and its close button. */
export const Toaster: Component = () => (
  <div
    class="fk-toaster"
    role="region"
    aria-label={t("kit:toast.notifications")}
    aria-live="polite"
  >
    <For each={toasts()}>
      {(x) => (
        <div class={`fk-toast fk-toast--${x.kind}`} role={x.kind === "error" ? "alert" : "status"}>
          <span class="fk-toast__icon" aria-hidden="true">
            {ICON[x.kind]}
          </span>
          <div class="fk-toast__text">
            <strong>{x.title}</strong>
            <Show when={x.body}>
              <span>{x.body}</span>
            </Show>
            <Show when={x.action}>
              {(a) => (
                <button
                  type="button"
                  class="fk-btn fk-btn--sm fk-toast__action"
                  onClick={() => act(x)}
                >
                  {a().label}
                </button>
              )}
            </Show>
          </div>
          <button
            type="button"
            class="fk-toast__close"
            aria-label={t("kit:toast.close")}
            onClick={() => dismiss(x.id)}
          >
            ×
          </button>
        </div>
      )}
    </For>
  </div>
);
