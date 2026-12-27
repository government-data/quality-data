import { createEffect, createUniqueId, onCleanup, Show, type Component, type JSX } from "solid-js";
import { Portal } from "solid-js/web";
// One icon by its own path: the package's index pulls in every icon,
// thousands of modules in development.
import X from "lucide-solid/icons/x";
import "./ui.css";
import { t } from "./i18n";
import { FOCUSABLE, trapTab } from "./confirm";
import { opened, takesEscape } from "./layers";

/**
 * Minimal modal dialog: fixed overlay, centered scrollable card, closes on
 * Escape, overlay click, or the header button. Rendered through a portal so
 * host stacking contexts never clip it. `locked` keeps it open (no close
 * button, Escape or overlay click) while something must not be interrupted.
 * Opened, it takes the focus (unless a field of its own did) and gives it
 * back when it closes; opened from another dialog, Escape closes only it.
 * Tab and Shift+Tab stay inside the top dialog. `role="alertdialog"` (a
 * confirmation) with `describedBy` naming what it asks; `initialFocus`
 * picks the control that takes the focus when it opens.
 */
export const Modal: Component<{
  open: boolean;
  title: string;
  onClose: () => void;
  locked?: boolean;
  /** `wide`: almost the whole screen, for content that needs room (a flow's
   *  documentation); `narrow`: a short question (a confirmation). */
  size?: "wide" | "narrow";
  role?: "dialog" | "alertdialog";
  /** The id of the element that says what the dialog asks. */
  describedBy?: string;
  /** The control focused when it opens (else the dialog itself). */
  initialFocus?: () => HTMLElement | undefined;
  children: JSX.Element;
}> = (props) => {
  let box: HTMLDivElement | undefined;
  const titleId = createUniqueId();
  createEffect(() => {
    if (!props.open) return;
    const layer = opened();
    const before = document.activeElement;
    queueMicrotask(() => {
      const first = props.initialFocus?.();
      if (first && first.isConnected) first.focus();
      else if (box && !box.contains(document.activeElement)) box.focus();
    });
    const onKey = (e: KeyboardEvent) => {
      // A popup of its own drawn elsewhere (a portal) keeps its Tab.
      const elsewhere =
        document.activeElement instanceof HTMLElement &&
        document.activeElement !== document.body &&
        !box?.contains(document.activeElement);
      if (e.key === "Tab" && box && layer.top() && !elsewhere) {
        const inside = [...box.querySelectorAll<HTMLElement>(FOCUSABLE)];
        const active = document.activeElement as HTMLElement | null;
        const to = trapTab(inside, active && inside.includes(active) ? active : null, e.shiftKey);
        if (to) {
          e.preventDefault();
          to.focus();
        } else if (inside.length === 0) e.preventDefault();
        return;
      }
      if (takesEscape(layer, e) && !props.locked) props.onClose();
    };
    document.addEventListener("keydown", onKey);
    onCleanup(() => {
      layer.closed();
      document.removeEventListener("keydown", onKey);
      if (before instanceof HTMLElement && before.isConnected) before.focus();
    });
  });

  return (
    <Show when={props.open}>
      <Portal>
        <div
          class="fk-modal__overlay"
          onClick={(e) => {
            if (e.target === e.currentTarget && !props.locked) props.onClose();
          }}
        >
          <div
            ref={box}
            tabIndex={-1}
            class="fk-modal"
            classList={{
              "fk-modal--wide": props.size === "wide",
              "fk-modal--narrow": props.size === "narrow",
            }}
            role={props.role ?? "dialog"}
            aria-modal="true"
            aria-labelledby={titleId}
            aria-describedby={props.describedBy}
          >
            <header class="fk-modal__header">
              <h2 class="fk-modal__title" id={titleId}>
                {props.title}
              </h2>
              <Show when={!props.locked}>
                <button
                  type="button"
                  class="fk-btn fk-btn--sm"
                  aria-label={t("kit:close")}
                  onClick={() => props.onClose()}
                >
                  <X size={16} />
                </button>
              </Show>
            </header>
            <div class="fk-modal__body">{props.children}</div>
          </div>
        </div>
      </Portal>
    </Show>
  );
};
