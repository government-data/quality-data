import { For, Show, type Component, type JSX } from "solid-js";
import { t } from "../i18n";
import { Tip } from "../Tip";
import { named } from "./refusal";

/**
 * What a dimension covers (the methodology's table, guide «Cómo se mide la
 * calidad»), in three lines: its name, its definition and an example.
 */
export const DimensionHelp: Component<{ dimension: string }> = (props) => {
  const part = (p: string) =>
    t(`quality:mapForm.dimensionHelp.${props.dimension}.${p}`, { defaultValue: "" });
  return (
    <span class="qd-tooltip__parts">
      <strong class="qd-tooltip__title">{named("dimension", props.dimension)}</strong>
      <Show when={part("definition")}>
        <span>{part("definition")}</span>
      </Show>
      <Show when={part("example")}>
        <span>
          {t("quality:mapForm.exampleLead")} {part("example")}
        </span>
      </Show>
    </span>
  );
};

/** A dimension's chip with its help on hover and focus; `chip` draws it, naming the help. */
export const DimensionTip: Component<{
  dimension: string;
  chip: (describedBy: string) => JSX.Element;
}> = (props) => (
  <Tip text={<DimensionHelp dimension={props.dimension} />}>{(id) => props.chip(id)}</Tip>
);

/** A field's dimensions, only shown (the mapping as read): chips with their help. */
export const DimensionChips: Component<{ dimensions: string[]; locked?: boolean }> = (props) => (
  <div class="qd-chips">
    <For each={props.dimensions}>
      {(d) => (
        <DimensionTip
          dimension={d}
          chip={(id) => (
            <span
              class="qd-chip qd-chip--on qd-chip--static"
              tabindex="0"
              aria-describedby={id}
              title={props.locked ? t("quality:mapForm.governed") : undefined}
            >
              {props.locked ? `🔒 ${named("dimension", d)}` : named("dimension", d)}
            </span>
          )}
        />
      )}
    </For>
  </div>
);
