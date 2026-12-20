import { For, Show, type Component } from "solid-js";
import { t } from "../i18n";
import type { ChangeIn, MapFormOut, UnmappedOut } from "./api";
import { touchesRules } from "./changeSet";

/** What the form is, read-only when one may change nothing, and what the entity's configuration fixes. */
const EditorIntro: Component<{ f: MapFormOut }> = (props) => (
  <p class="qd-hint">
    {t("quality:mapForm.introEdit")}
    <Show when={!props.f.may.manage && !props.f.may.edit_rules}>
      {" "}
      <strong>{t("quality:mapForm.readOnly")}</strong>
    </Show>
    <Show when={props.f.governed.measures}> 🔒 {t("quality:mapForm.measuresGoverned")}</Show>
  </p>
);

/** The form's intro, then the dashboard switch, "Editar" and "Agregar columna". */
export const Toolbar: Component<{
  f: MapFormOut;
  editing: boolean;
  unmapped: UnmappedOut[];
  onEdit: () => void;
  onDashboard: (shown: boolean) => void;
  onAdd: (u: UnmappedOut) => void;
}> = (props) => (
  <>
    <EditorIntro f={props.f} />
    <div class="qd-form-options">
      <label class="qd-check">
        <input
          type="checkbox"
          checked={props.f.dashboard}
          disabled={!props.f.may.manage}
          onChange={(e) => props.onDashboard(e.currentTarget.checked)}
        />
        {t("quality:mapForm.dashboard", { title: props.f.dashboard_title })}
        <small class="qd-hint"> {t("quality:mapForm.dashboardHint")}</small>
      </label>
      <div class="qd-end">
        <Show when={!props.editing}>
          <button
            type="button"
            class="fk-btn"
            disabled={!props.f.may.manage && !props.f.may.edit_rules}
            onClick={() => props.onEdit()}
          >
            {t("quality:mapForm.edit")}
          </button>
        </Show>
        <Show when={props.editing && props.f.may.manage && props.unmapped.length > 0}>
          <select
            aria-label={t("quality:mapForm.addColumn")}
            value=""
            onChange={(e) => {
              const u = props.unmapped.find((x) => x.proposal.column === e.currentTarget.value);
              if (u) props.onAdd(u);
            }}
          >
            <option value="">{t("quality:mapForm.addColumn")}</option>
            <For each={props.unmapped}>
              {(u) => <option value={u.proposal.column}>{u.proposal.column}</option>}
            </For>
          </select>
        </Show>
      </div>
    </div>
  </>
);

/** A column being added: its badge, its panel and taking it back. */
export const NewRow: Component<{ column: string; open: () => void; drop: () => void }> = (
  props,
) => (
  <tr>
    <td class="qd-mono" colspan={7}>
      {props.column}
    </td>
    <td>
      <span class="qd-badge">{t("quality:mapForm.badge.new")}</span>
    </td>
    <td>
      <button type="button" class="fk-btn fk-btn--small" onClick={() => props.open()}>
        {t("quality:mapForm.viewEdit")}
      </button>
      <button type="button" class="fk-btn fk-btn--small" onClick={() => props.drop()}>
        {t("quality:mapForm.removeField")}
      </button>
    </td>
  </tr>
);

/** How many changes, where the rules go, and "Guardar cambios". */
export const SaveBar: Component<{
  f: MapFormOut;
  changes: ChangeIn[];
  busy: boolean;
  onSave: () => void;
}> = (props) => (
  <div class="qd-actions">
    <span class="qd-hint">
      {t("quality:mapForm.changes", { count: props.changes.length })}
      <Show when={touchesRules(props.changes)}>
        {" · "}
        {t(`quality:mapForm.liveOrDraft.${props.f.may.approve ? "live" : "draft"}`)}
      </Show>
    </span>
    <button
      type="button"
      class="fk-btn fk-btn--primary"
      disabled={props.busy || props.changes.length === 0}
      onClick={() => props.onSave()}
    >
      {props.busy ? t("quality:mapForm.saving") : t("quality:mapForm.save")}
    </button>
  </div>
);
