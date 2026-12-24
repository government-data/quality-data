import { Index, type Component, type JSX } from "solid-js";
import { tabFor } from "./tabKeys";

/**
 * A row of tabs; the page shows the panel of the one chosen. Only the chosen
 * tab is in the Tab order; arrows, Home and End choose another. With
 * `idPrefix` each tab is `<prefix>-tab-<id>` and controls `<prefix>-panel-<id>`.
 * A tab may carry a mark before its label (its state), a title (said on
 * hover) and a class of its own. Tabs are kept by position, so a list
 * asked again (a state changed) keeps the focused button.
 */
export const Tabs: Component<{
  tabs: { id: string; label: string; mark?: JSX.Element; title?: string; class?: string }[];
  current: string;
  onChoose: (id: string) => void;
  idPrefix?: string;
  /** What the row of tabs is, for assistive technology. */
  label?: string;
}> = (props) => {
  const move = (e: KeyboardEvent, at: number) => {
    const to = tabFor(e.key, at, props.tabs.length);
    if (to === undefined) return;
    e.preventDefault();
    const list = (e.currentTarget as HTMLElement).parentElement;
    props.onChoose(props.tabs[to].id);
    list?.querySelectorAll<HTMLElement>('[role="tab"]')[to]?.focus();
  };
  return (
    <div class="qd-tabs" role="tablist" aria-label={props.label}>
      <Index each={props.tabs}>
        {(tab, i) => (
          <button
            type="button"
            role="tab"
            class={tab().class ? `qd-tab ${tab().class}` : "qd-tab"}
            title={tab().title}
            id={props.idPrefix ? `${props.idPrefix}-tab-${tab().id}` : undefined}
            aria-controls={props.idPrefix ? `${props.idPrefix}-panel-${tab().id}` : undefined}
            aria-selected={props.current === tab().id}
            tabindex={props.current === tab().id ? 0 : -1}
            onClick={() => props.onChoose(tab().id)}
            onKeyDown={(e) => move(e, i)}
          >
            {tab().mark}
            {tab().label}
          </button>
        )}
      </Index>
    </div>
  );
};
