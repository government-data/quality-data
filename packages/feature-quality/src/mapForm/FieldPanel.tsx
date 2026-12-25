import { For, Show, type Component } from "solid-js";
import { t } from "../i18n";
import {
  mapFormApi,
  type ChangeIn,
  type FieldOut,
  type MapFormOut,
  type ValidationOut,
} from "./api";
import { addedRules, keyOf, viewed } from "./changeSet";
import { Chips } from "./ColumnRow";
import { DimensionPicker } from "./DimensionPicker";
import { KeyCheck } from "./KeyCheck";
import { sameKey } from "./keyCounts";
import {
  addOnField,
  pendingKind,
  pendingValidations,
  removeOnField,
  type FieldEdit,
} from "./dimensions";
import { toggled } from "./newTable";
import { named } from "./refusal";
import { CodeDetails } from "../RuleCode";

const SEVERITIES = ["blocking", "major", "minor"];
const SILVER = ["text", "number", "date", "boolean"];

/** The field's validations: severity and remove, each its own change. */
const Rules: Component<{
  f: FieldOut;
  editable: boolean;
  change: (c: ChangeIn) => void;
}> = (props) => (
  <Show
    when={props.f.rules.length > 0}
    fallback={<p class="qd-hint">{t("quality:mapForm.noRules")}</p>}
  >
    <ul class="qd-rules-list">
      <For each={props.f.rules}>
        {(r) => (
          <li>
            <span class="qd-mono">{r.id}</span>
            <Show when={r.from_map}>
              <small class="qd-hint"> · {t("quality:mapForm.fromMap")}</small>
            </Show>
            <select
              value={r.severity ?? "major"}
              disabled={!props.editable}
              onChange={(e) =>
                props.change({
                  op: "set_severity",
                  file: r.file,
                  id: r.id,
                  severity: e.currentTarget.value,
                })
              }
            >
              <For each={SEVERITIES}>
                {(s) => <option value={s}>{named("severity", s)}</option>}
              </For>
            </select>
            <button
              type="button"
              class="fk-btn fk-btn--small"
              disabled={!props.editable}
              onClick={() => props.change({ op: "remove_rule", file: r.file, id: r.id })}
            >
              {t("quality:mapForm.removeRule")}
            </button>
            <Show when={r.code}>{(code) => <CodeDetails id={r.id} code={code()} />}</Show>
          </li>
        )}
      </For>
    </ul>
  </Show>
);

/**
 * The field in the key or not: locked when the entity's configuration
 * governs the dataset; while the key differs from the saved one, how
 * unique it would be.
 */
const KeyChoice: Component<{
  form: MapFormOut;
  field: FieldOut;
  inKey: string[];
  editable: boolean;
  change: (c: ChangeIn) => void;
}> = (props) => {
  const locked = () => props.form.governed.key;
  const changed = () => !sameKey(props.inKey, props.form.key);
  return (
    <>
      <label class="qd-check">
        <input
          type="checkbox"
          checked={props.inKey.includes(props.field.field)}
          disabled={!props.editable || locked()}
          onChange={(e) =>
            props.change({
              op: "set_key",
              fields: toggled(props.inKey, props.field.field, e.currentTarget.checked),
            })
          }
        />
        {locked() ? `🔒 ${t("quality:mapForm.col.key")}` : t("quality:mapForm.col.key")}
        <small class="qd-hint">
          {" "}
          {locked()
            ? t("quality:mapForm.keyGoverned", { by: props.form.governed.key_by ?? "" })
            : t("quality:mapForm.keyWarning")}
        </small>
      </label>
      <Show when={props.editable && !locked() && changed()}>
        <KeyCheck
          keyFields={props.inKey}
          ask={(key) => mapFormApi.checkDatasetKey(props.form.dataset, key)}
        />
      </Show>
    </>
  );
};

/** Description, type, key and negatives: the mapping's own. */
const Basics: Component<{
  form: MapFormOut;
  field: FieldOut;
  f: FieldOut;
  inKey: string[];
  editable: boolean;
  change: (c: ChangeIn) => void;
}> = (props) => (
  <>
    <label class="qd-field">
      <span>{t("quality:mapForm.description")}</span>
      <input
        value={props.f.description ?? ""}
        disabled={!props.editable}
        onChange={(e) =>
          props.change({ op: "describe", field: props.field.field, text: e.currentTarget.value })
        }
      />
    </label>
    <label class="qd-field">
      <span>{t("quality:mapForm.col.type")}</span>
      <select
        value={props.f.silver}
        disabled={!props.editable || props.form.type_locked}
        onChange={(e) =>
          props.change({ op: "set_type", field: props.field.field, silver: e.currentTarget.value })
        }
      >
        <For each={SILVER}>{(s) => <option value={s}>{named("silver", s)}</option>}</For>
      </select>
      <Show when={props.form.type_locked}>
        <small>{t("quality:mapForm.typeLocked")}</small>
      </Show>
    </label>
    <KeyChoice
      form={props.form}
      field={props.field}
      inKey={props.inKey}
      editable={props.editable}
      change={props.change}
    />
    <Show when={props.field.negatives_option}>
      <label class="qd-check">
        <input
          type="checkbox"
          checked={props.f.negatives}
          disabled={!props.editable}
          onChange={(e) =>
            props.change({
              op: "set_negatives",
              field: props.field.field,
              on: e.currentTarget.checked,
            })
          }
        />
        {t("quality:mapForm.negatives")}
      </label>
    </Show>
  </>
);

/** The defaults' validations the field lacks, unchecked until ticked. */
const Suggested: Component<{
  field: FieldOut;
  offered: ValidationOut[];
  added: string[];
  editable: boolean;
  change: (c: ChangeIn) => void;
  drop: (match: (c: ChangeIn) => boolean) => void;
}> = (props) => (
  <Show when={props.offered.length > 0}>
    <h4>{t("quality:mapForm.suggestions")}</h4>
    <p class="qd-hint">{t("quality:mapForm.suggestionsHint")}</p>
    <For each={props.offered}>
      {(v) => (
        <>
          <label class="qd-check" title={v.detail ?? v.alert}>
            <input
              type="checkbox"
              checked={props.added.includes(v.id)}
              disabled={!props.editable}
              onChange={(e) =>
                e.currentTarget.checked
                  ? props.change({ op: "add_rule", field: props.field.field, id: v.id })
                  : props.drop(
                      (c) => c.op === "add_rule" && c.field === props.field.field && c.id === v.id,
                    )
              }
            />
            {v.label} · {named("dimension", v.dimension)} · {named("severity", v.severity)}
          </label>
          <CodeDetails id={v.id} code={v.code} />
        </>
      )}
    </For>
  </Show>
);

/**
 * A mapped field's configuration in the side panel (decision 0111, point
 * 3): description, type, key, roles, dimensions and validations; the
 * defaults' suggestions for what it lacks, unchecked. Each edit is a
 * change of the page's set; nothing is saved here.
 */
export const FieldPanel: Component<{
  form: MapFormOut;
  field: FieldOut;
  changes: ChangeIn[];
  editing: boolean;
  change: (c: ChangeIn) => void;
  drop: (match: (c: ChangeIn) => boolean) => void;
  onClose: () => void;
}> = (props) => {
  const f = () => viewed(props.field, props.changes);
  const mapping = () => props.editing && props.form.may.manage;
  const rules = () => props.editing && (props.form.may.edit_rules || props.form.may.approve);
  const governedRole = (r: string) => props.form.governed.roles.includes(r);
  const key = () => keyOf(props.form.key, props.changes);
  const added = () => addedRules(props.changes, props.field.field);
  const name = () => props.field.field;
  const chips = () => [
    ...new Set([
      ...props.field.measures,
      ...props.field.suggestions.measures.map((m) => m.dimension),
      ...f().measures,
    ]),
  ];
  const edit = (e: FieldEdit) => {
    props.drop(e.drop);
    for (const c of e.add) props.change(c);
  };
  return (
    <aside class="qd-side-panel" aria-label={name()}>
      <header>
        <strong class="qd-mono">{name()}</strong>
        <small class="qd-hint qd-mono"> ← {props.field.column}</small>
        <button type="button" class="fk-btn fk-btn--small" onClick={props.onClose}>
          {t("quality:mapForm.close")}
        </button>
      </header>
      <Basics
        form={props.form}
        field={props.field}
        f={f()}
        inKey={key()}
        editable={!!mapping()}
        change={props.change}
      />
      <h4>{t("quality:mapForm.col.roles")}</h4>
      <Chips
        offered={[...new Set([...props.field.roles, ...props.field.suggestions.roles])]}
        on={f().roles}
        label={(r) => (governedRole(r) ? `🔒 ${r}` : r)}
        disabled={!mapping()}
        onChange={(roles) => props.change({ op: "set_roles", field: name(), roles })}
      />
      <h4>{t("quality:mapForm.col.dimensions")}</h4>
      <DimensionPicker
        chips={chips()}
        on={f().measures}
        addable={props.field.addable}
        kind={pendingKind(props.changes, name())}
        disabled={!rules() || props.form.governed.measures}
        onAdd={(a) => edit(addOnField(props.field, a))}
        onRemove={(d) => edit(removeOnField(props.field, d))}
      />
      <h4>{t("quality:mapForm.rules")}</h4>
      <Rules f={f()} editable={!!rules()} change={props.change} />
      <Suggested
        field={props.field}
        offered={pendingValidations(props.field, props.changes)}
        added={added()}
        editable={!!rules()}
        change={props.change}
        drop={props.drop}
      />
    </aside>
  );
};
