import { For, Show, type Component } from "solid-js";
import { RuleAddIcon } from "../AddRule";
import { t } from "../i18n";
import type { ChangeIn, FieldOut, MapFormOut } from "./api";
import { badge, keyOf, viewed, type Badge } from "./changeSet";
import type { DraftOfFile } from "./fieldRules";
import { named } from "./refusal";
import { DimensionChips } from "./DimensionTip";

/** How a row reaches the field's rules: the editor's address, or why not now. */
export interface ToRules {
  go: () => void;
  /** The mapping has unsaved changes: leaving it would lose them. */
  blocked: boolean;
  /** May write rules (a draft or `main`). */
  writes: boolean;
  /** A new rule in the field's own file; none when its name makes no file. */
  add?: () => void;
}

/** «Añadir regla»: the icon alone, its words in its label; for who writes rules. */
const AddRuleButton: Component<{ to: ToRules }> = (props) => (
  <Show when={props.to.writes && props.to.add}>
    {(add) => (
      <button
        type="button"
        class="fk-btn fk-btn--small qd-rule-add"
        title={
          props.to.blocked ? t("quality:mapForm.rulesBlocked") : t("quality:mapForm.addRuleHint")
        }
        aria-label={t("quality:mapForm.addRule")}
        disabled={props.to.blocked}
        onClick={() => add()()}
      >
        <RuleAddIcon />
      </button>
    )}
  </Show>
);

/** _Validaciones_: how many rules name the field, a button to their editor. */
const RulesCount: Component<{ count: number; to: ToRules }> = (props) => {
  const hint = () => {
    if (props.to.blocked) return t("quality:mapForm.rulesBlocked");
    if (!props.to.writes) return t("quality:mapForm.rulesView");
    return props.count === 0
      ? t("quality:mapForm.rulesFirst")
      : t("quality:mapForm.rulesOpen", { count: props.count });
  };
  return (
    <button
      type="button"
      class="fk-btn fk-btn--small qd-rules-count"
      title={hint()}
      aria-label={hint()}
      disabled={props.to.blocked}
      onClick={() => props.to.go()}
    >
      {props.count}
    </button>
  );
};

/** _Estado_: the row's unsaved change, else a draft of its rules waiting. */
const State: Component<{ badge: Badge; draft?: DraftOfFile }> = (props) => (
  <Show
    when={props.badge}
    fallback={
      <Show when={props.draft}>
        {(d) => (
          <span class="qd-badge" title={t("quality:mapForm.state.draftHint", { file: d().file })}>
            {t("quality:mapForm.state.draft")}
          </span>
        )}
      </Show>
    }
  >
    {(x) => <span class="qd-badge">{t(`quality:mapForm.badge.${x()}`)}</span>}
  </Show>
);

/** _Opciones_: view/edit the field, its rules, remove it while editing. */
const Options: Component<{
  manage: boolean;
  editing: boolean;
  removed: boolean;
  to: ToRules;
  open: () => void;
  remove: (on: boolean) => void;
}> = (props) => (
  <td>
    <div class="qd-row-options">
      <button type="button" class="fk-btn fk-btn--small" onClick={props.open}>
        {t("quality:mapForm.viewEdit")}
      </button>
      <button
        type="button"
        class="fk-btn fk-btn--small"
        disabled={props.to.blocked}
        title={props.to.blocked ? t("quality:mapForm.rulesBlocked") : undefined}
        onClick={() => props.to.go()}
      >
        {t("quality:mapForm.editRules")}
      </button>
      <Show when={props.editing && props.manage}>
        <button
          type="button"
          class="fk-btn fk-btn--small"
          onClick={() => props.remove(!props.removed)}
        >
          {props.removed ? t("quality:mapForm.restoreField") : t("quality:mapForm.removeField")}
        </button>
      </Show>
    </div>
  </td>
);

/** One mapped field's row: read-only, its state, its rules and its options. */
export const FieldRow: Component<{
  form: MapFormOut;
  f: FieldOut;
  changes: ChangeIn[];
  editing: boolean;
  draft?: DraftOfFile;
  rules: ToRules;
  open: () => void;
  remove: (on: boolean) => void;
}> = (props) => {
  const v = () => viewed(props.f, props.changes);
  const b = () => badge(props.changes, props.f.field);
  const locked = (r: string) => props.form.governed.roles.includes(r);
  return (
    <tr classList={{ "qd-muted": b() === "removed" }}>
      <td class="qd-mono">{props.f.field}</td>
      <td class="qd-mono">{props.f.column}</td>
      <td>{named("silver", v().silver)}</td>
      <td>{keyOf(props.form.key, props.changes).includes(props.f.field) ? "🔑" : ""}</td>
      <td>
        <div class="qd-chips">
          <For each={v().roles}>
            {(r) => (
              <span
                class="qd-chip qd-chip--on qd-chip--static"
                title={locked(r) ? t("quality:mapForm.governed") : undefined}
              >
                {locked(r) ? `🔒 ${r}` : r}
              </span>
            )}
          </For>
        </div>
      </td>
      <td>
        <DimensionChips dimensions={v().measures} locked={props.form.governed.measures} />
      </td>
      <td>
        <div class="qd-row-options">
          <RulesCount count={v().rules.length} to={props.rules} />
          <AddRuleButton to={props.rules} />
        </div>
      </td>
      <td>
        <State badge={b()} draft={props.draft} />
      </td>
      <Options
        manage={props.form.may.manage}
        editing={props.editing}
        removed={b() === "removed"}
        to={props.rules}
        open={props.open}
        remove={props.remove}
      />
    </tr>
  );
};
