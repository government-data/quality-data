import { For, Show, type Component } from "solid-js";
import { t } from "../i18n";
import { optionOf, optionValue, pickable, type AddableOut } from "./dimensions";
import { named } from "./refusal";
import { DimensionTip } from "./DimensionTip";

/** A dimension's chip label: validity with its kind when one was chosen. */
export const dimensionLabel = (d: string, kind?: string | null) =>
  kind ? `${named("dimension", d)} · ${t(`quality:mapForm.kind.${kind}`)}` : named("dimension", d);

/** An option of the picker: the dimension (and kind), or why it cannot be added. */
const optionText = (a: AddableOut) =>
  a.unavailable
    ? `${named("dimension", a.dimension)} — ${t(`quality:mapForm.addDimension.why.${a.unavailable}`)}`
    : dimensionLabel(a.dimension, a.kind);

/**
 * A column's dimensions (decision 0111, the user's ruling of 2026-12-19):
 * chips for the ones on and the proposed ones (ticked on and off), and
 * «+ Dimensión», a native select with the catalog's other dimensions for
 * this column; those that cannot be written for one field show disabled,
 * with why. Removing completeness is allowed, with a gentle hint.
 */
export const DimensionPicker: Component<{
  /** The chips: the proposed dimensions and those on. */
  chips: string[];
  on: string[];
  addable: AddableOut[];
  /** Validity's kind, when the person chose one. */
  kind?: string | null;
  disabled?: boolean;
  onAdd: (a: AddableOut) => void;
  onRemove: (dimension: string) => void;
}> = (props) => {
  const isOn = (d: string) => props.on.includes(d);
  const toggle = (d: string, on: boolean) => {
    if (!on) return props.onRemove(d);
    const own = props.addable.find((a) => a.dimension === d && !a.unavailable);
    props.onAdd(own ?? { dimension: d, kind: null, validations: [], unavailable: null });
  };
  const options = () => pickable(props.addable, props.chips);
  const pick = (e: Event & { currentTarget: HTMLSelectElement }) => {
    const a = optionOf(props.addable, e.currentTarget.value);
    e.currentTarget.value = "";
    if (a && !a.unavailable) props.onAdd(a);
  };
  return (
    <div class="qd-chips">
      <For each={props.chips}>
        {(d) => (
          <DimensionTip
            dimension={d}
            chip={(id) => (
              <label class="qd-chip" classList={{ "qd-chip--on": isOn(d) }}>
                <input
                  type="checkbox"
                  checked={isOn(d)}
                  disabled={props.disabled}
                  aria-describedby={id}
                  onChange={(e) => toggle(d, e.currentTarget.checked)}
                />
                {dimensionLabel(d, d === "validity" ? props.kind : null)}
              </label>
            )}
          />
        )}
      </For>
      <Show when={!props.disabled && options().length > 0}>
        <select
          class="qd-chip-add"
          aria-label={t("quality:mapForm.addDimension.label")}
          title={t("quality:mapForm.addDimension.hint")}
          value=""
          onChange={pick}
        >
          <option value="">{t("quality:mapForm.addDimension.label")}</option>
          <For each={options()}>
            {(a) => (
              <option value={optionValue(a)} disabled={!!a.unavailable}>
                {optionText(a)}
              </option>
            )}
          </For>
        </select>
      </Show>
      <Show when={!props.disabled && !isOn("completeness")}>
        <small class="qd-hint qd-dim-hint">
          {t("quality:mapForm.addDimension.noCompleteness")}
        </small>
      </Show>
    </div>
  );
};
