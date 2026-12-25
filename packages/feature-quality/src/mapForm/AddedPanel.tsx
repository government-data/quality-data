import { For, type Component } from "solid-js";
import { t } from "../i18n";
import type { ChangeIn, UnmappedOut } from "./api";
import { Chips } from "./ColumnRow";
import { DimensionPicker } from "./DimensionPicker";
import { offered, toggled, withDimension, withoutDimension, type ColumnState } from "./newTable";
import { named } from "./refusal";
import { CodeDetails } from "../RuleCode";

type Add = Extract<ChangeIn, { op: "add_field" }>;

/** A column added from the table, with its defaults checked (decision 0111, "Agregar columna"). */
export function added(u: UnmappedOut): Add {
  const p = u.proposal;
  return {
    op: "add_field",
    column: p.column,
    description: null,
    roles: p.roles.filter((r) => r.checked).map((r) => r.role),
    measures: p.measures.map((m) => m.dimension),
    validations: p.validations.map((v) => v.id),
    negatives: p.negatives,
  };
}

/** The added column as the new table's form state, to share its dimension edits. */
function asState(u: UnmappedOut, add: Add): ColumnState {
  const p = u.proposal;
  const severity = new Map(
    [...p.validations, ...p.addable.flatMap((a) => a.validations)].map((v) => [v.id, v.severity]),
  );
  return {
    column: p.column,
    field: p.field,
    mapped: true,
    description: add.description ?? "",
    roles: add.roles ?? [],
    measures: add.measures ?? [],
    kind: add.validity_kind ?? null,
    validations: Object.fromEntries(
      (add.validations ?? []).map((id) => [id, severity.get(id) ?? "major"]),
    ),
    proposal: p,
  };
}

/** The `add_field` change after a dimension edit of its state. */
const fromState = (add: Add, s: ColumnState): Add => ({
  ...add,
  measures: s.measures,
  validations: Object.keys(s.validations),
  validity_kind: s.measures.includes("validity") ? s.kind : null,
});

/**
 * The side panel of a column being added: what of its defaults it keeps.
 * Each tick rewrites its one `add_field` change.
 */
export const AddedPanel: Component<{
  u: UnmappedOut;
  add: Add;
  replace: (next: Add) => void;
  onClose: () => void;
}> = (props) => {
  const p = () => props.u.proposal;
  const set = (patch: Partial<Add>) => props.replace({ ...props.add, ...patch });
  return (
    <aside class="qd-side-panel" aria-label={p().column}>
      <header>
        <strong class="qd-mono">{p().field}</strong>
        <small class="qd-hint qd-mono">
          {" "}
          ← {p().column} ({props.u.declared_type})
        </small>
        <button type="button" class="fk-btn fk-btn--small" onClick={props.onClose}>
          {t("quality:mapForm.close")}
        </button>
      </header>
      <label class="qd-field">
        <span>{t("quality:mapForm.description")}</span>
        <input
          value={props.add.description ?? ""}
          onChange={(e) => set({ description: e.currentTarget.value || null })}
        />
      </label>
      <p>
        {t("quality:mapForm.col.type")}: {named("silver", p().silver)}
      </p>
      <h4>{t("quality:mapForm.col.roles")}</h4>
      <Chips
        offered={p().roles.map((r) => r.role)}
        on={props.add.roles ?? []}
        label={(r) => r}
        onChange={(roles) => set({ roles })}
      />
      <h4>{t("quality:mapForm.col.dimensions")}</h4>
      <DimensionPicker
        chips={[
          ...new Set([...p().measures.map((m) => m.dimension), ...(props.add.measures ?? [])]),
        ]}
        on={props.add.measures ?? []}
        addable={p().addable}
        kind={props.add.validity_kind}
        onAdd={(a) =>
          props.replace(fromState(props.add, withDimension(asState(props.u, props.add), a)))
        }
        onRemove={(d) =>
          props.replace(fromState(props.add, withoutDimension(asState(props.u, props.add), d)))
        }
      />
      <h4>{t("quality:mapForm.col.validations")}</h4>
      <For each={offered(asState(props.u, props.add))}>
        {(v) => (
          <>
            <label class="qd-check" title={v.detail ?? v.alert}>
              <input
                type="checkbox"
                checked={(props.add.validations ?? []).includes(v.id)}
                onChange={(e) =>
                  set({
                    validations: toggled(
                      props.add.validations ?? [],
                      v.id,
                      e.currentTarget.checked,
                    ),
                  })
                }
              />
              {v.label} · {named("severity", v.severity)}
            </label>
            <CodeDetails id={v.id} code={v.code} />
          </>
        )}
      </For>
    </aside>
  );
};
