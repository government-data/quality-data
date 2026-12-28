import { createSignal, createUniqueId, type Component, type JSX } from "solid-js";
import { Portal } from "solid-js/web";

/**
 * A short help shown on hover and on keyboard focus of what it wraps, drawn
 * over the page (not cut by a scrolling table or a dialog). The wrapped
 * element names it with `aria-describedby` (the id handed to `children`);
 * Escape hides it.
 */
export const Tip: Component<{
  /** Its text, or parts laid out (a title, lines). */
  text: JSX.Element;
  children: (describedBy: string) => JSX.Element;
}> = (props) => {
  const id = `qd-tip-${createUniqueId()}`;
  const [at, setAt] = createSignal<{ left: number; top: number }>();
  const show = (e: Event) => {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const left = Math.max(8, Math.min(r.left, window.innerWidth - 8 - 288));
    setAt({ left, top: r.bottom + 6 });
  };
  const hide = () => setAt(undefined);
  return (
    <span
      class="qd-tipped"
      onMouseEnter={show}
      onMouseLeave={hide}
      onFocusIn={show}
      onFocusOut={hide}
      onKeyDown={(e) => {
        if (e.key === "Escape") hide();
      }}
    >
      {props.children(id)}
      {/* Always in the page, so `aria-describedby` reads it; shown on hover or focus. */}
      <Portal>
        <div
          id={id}
          role="tooltip"
          class="qd-tooltip"
          hidden={!at()}
          style={at() ? { left: `${at()!.left}px`, top: `${at()!.top}px` } : undefined}
        >
          {props.text}
        </div>
      </Portal>
    </span>
  );
};
