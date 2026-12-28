import { For, Show, type Component } from "solid-js";
import { t } from "../i18n";
import type { ValidationOut } from "./api";
import { DimensionPicker } from "./DimensionPicker";
import { offered, toggled, withDimension, withoutDimension, type ColumnState } from "./newTable";
import { named } from "./refusal";
import { CodeDetails } from "../RuleCode";
import { withSeverity } from "../codeSeverity";

const SEVERITIES = ["blocking", "major", "minor"];

/** Chips that tick on and off: roles or dimensions. */
export const Chips: Component<{
  offered: string[];
  on: string[];
  label: (name: string) => string;
  disabled?: boolean;
  onChange: (next: string[]) => void;
}> = (props) => (
  <div class="qd-chips">
    <For each={props.offered}>
      {(name) => (
        <label class="qd-chip" classList={{ "qd-chip--on": props.on.includes(name) }}>
          <input
            type="checkbox"
            checked={props.on.includes(name)}
            disabled={props.disabled}
            onChange={(e) => props.onChange(toggled(props.on, name, e.currentTarget.checked))}
          />
          {props.label(name)}
        </label>
      )}
    </For>
  </div>
);

/** A column's validations: kept or not, each with its severity. */
const Validations: Component<{
  offered: ValidationOut[];
  kept: Record<string, string>;
  disabled: boolean;
  onChange: (next: Record<string, string>) => void;
}> = (props) => (
  <For each={props.offered}>
    {(v) => {
      const kept = () => v.id in props.kept;
      const keep = (on: boolean) => {
        const next = { ...props.kept };
        if (on) next[v.id] = v.severity;
        else delete next[v.id];
        props.onChange(next);
      };
      return (
        <div class="qd-validation" title={v.detail ?? v.alert}>
          <label>
            <input
              type="checkbox"
              checked={kept()}
              disabled={props.disabled}
              onChange={(e) => keep(e.currentTarget.checked)}
            />
            {v.label}
          </label>
          <select
            value={props.kept[v.id] ?? v.severity}
            disabled={props.disabled || !kept()}
            onChange={(e) => props.onChange({ ...props.kept, [v.id]: e.currentTarget.value })}
          >
            <For each={SEVERITIES}>{(s) => <option value={s}>{named("severity", s)}</option>}</For>
          </select>
          <CodeDetails id={v.id} code={withSeverity(v.code, props.kept[v.id])} />
        </div>
      );
    }}
  </For>
);

/**
 * One column of a new table (decision 0111, point 3): mapped or not, its
 * description, key, roles, dimensions and validations with their severity,
 * as proposed until the person changes them.
 */
export const ColumnRow: Component<{
  c: ColumnState;
  inKey: boolean;
  negatives: boolean;
  onChange: (next: ColumnState) => void;
  onKey: (on: boolean) => void;
  onNegatives: (on: boolean) => void;
}> = (props) => {
  const set = (patch: Partial<ColumnState>) => props.onChange({ ...props.c, ...patch });
  const off = () => !props.c.mapped;
  const chips = () => [
    ...new Set([...props.c.proposal.measures.map((m) => m.dimension), ...props.c.measures]),
  ];
  return (
    <tr classList={{ "qd-muted": off() }}>
      <td>
        <input
          type="checkbox"
          aria-label={t("quality:mapForm.col.map")}
          checked={props.c.mapped}
          onChange={(e) => set({ mapped: e.currentTarget.checked })}
        />
      </td>
      <td>
        <div class="qd-mono">{props.c.column}</div>
        <Show when={props.c.field !== props.c.column}>
          <small class="qd-hint qd-mono">→ {props.c.field}</small>
        </Show>
        <input
          class="qd-input-small"
          placeholder={t("quality:mapForm.description")}
          value={props.c.description}
          disabled={off()}
          onInput={(e) => set({ description: e.currentTarget.value })}
        />
      </td>
      <td>
        {named("silver", props.c.proposal.silver)}
        <Show when={props.c.proposal.negatives_option}>
          <label class="qd-check-small">
            <input
              type="checkbox"
              checked={props.negatives}
              disabled={off()}
              onChange={(e) => props.onNegatives(e.currentTarget.checked)}
            />
            {t("quality:mapForm.negatives")}
          </label>
        </Show>
      </td>
      <td>
        <input
          type="checkbox"
          aria-label={t("quality:mapForm.col.key")}
          checked={props.inKey}
          disabled={off()}
          onChange={(e) => props.onKey(e.currentTarget.checked)}
        />
      </td>
      <td>
        <Chips
          offered={props.c.proposal.roles.map((r) => r.role)}
          on={props.c.roles}
          label={(r) => r}
          disabled={off()}
          onChange={(roles) => set({ roles })}
        />
      </td>
      <td>
        <DimensionPicker
          chips={chips()}
          on={props.c.measures}
          addable={props.c.proposal.addable}
          kind={props.c.kind}
          disabled={off()}
          onAdd={(a) => props.onChange(withDimension(props.c, a))}
          onRemove={(d) => props.onChange(withoutDimension(props.c, d))}
        />
      </td>
      <td>
        <Validations
          offered={offered(props.c)}
          kept={props.c.validations}
          disabled={off()}
          onChange={(validations) => set({ validations })}
        />
      </td>
    </tr>
  );
};
