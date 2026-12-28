import { createSignal, For, Show, type Component } from "solid-js";
import { createStore, unwrap, type SetStoreFunction } from "solid-js/store";
import { QualityError } from "./apiCore";
import { t } from "./i18n";
import {
  check,
  fromForm,
  newOverride,
  toForm,
  type Choice,
  type FormError,
  type OverrideForm,
  type RulesForm,
  type SettingsForm,
} from "./loads";
import { loadsApi, type MonitoringView } from "./loadsApi";
import { notify } from "./Notify";

const errorOf = (errors: FormError[], field: string, table?: string) =>
  errors.some((e) => e.field === field && e.table === table);

/** A three-way choice: as the source, yes, no. */
const ChoiceField: Component<{
  label: string;
  value: Choice;
  disabled: boolean;
  /** The empty choice's text: "as the source" unless said. */
  empty?: string;
  hint?: string;
  set: (c: Choice) => void;
}> = (props) => (
  <label class="qd-field">
    <span>{props.label}</span>
    <select
      value={props.value}
      disabled={props.disabled}
      onChange={(e) => props.set(e.currentTarget.value as Choice)}
    >
      <option value="">{props.empty ?? t("quality:loads.settings.inherit")}</option>
      <option value="on">{t("quality:loads.settings.yes")}</option>
      <option value="off">{t("quality:loads.settings.no")}</option>
    </select>
    <Show when={props.hint}>
      <small>{props.hint}</small>
    </Show>
  </label>
);

/** A number field; `bad` marks it refused. */
const NumberField: Component<{
  label: string;
  hint?: string;
  value: string;
  bad: boolean;
  disabled: boolean;
  placeholder?: string;
  set: (v: string) => void;
}> = (props) => (
  <label class="qd-field">
    <span>{props.label}</span>
    <input
      inputmode="decimal"
      value={props.value}
      placeholder={props.placeholder}
      disabled={props.disabled}
      aria-invalid={props.bad}
      onInput={(e) => props.set(e.currentTarget.value)}
    />
    <Show when={props.hint}>
      <small>{props.hint}</small>
    </Show>
  </label>
);

/** The source's own rules and where a load out of range is told. */
const RulesFields: Component<{
  f: SettingsForm;
  setF: SetStoreFunction<SettingsForm>;
  errors: FormError[];
  ro: boolean;
}> = (props) => {
  const f = props.f;
  const setF = props.setF;
  const errors = () => props.errors;
  const ro = () => props.ro;
  return (
    <div class="qd-form-options">
      <label class="qd-check">
        <input
          type="checkbox"
          checked={f.rules.enabled}
          disabled={ro()}
          onChange={(e) => setF("rules", "enabled", e.currentTarget.checked)}
        />
        {t("quality:loads.settings.enabled")}
      </label>
      <NumberField
        label={t("quality:loads.settings.sensitivity")}
        hint={t("quality:loads.settings.sensitivityHint")}
        value={f.rules.sensitivity}
        bad={errorOf(errors(), "sensitivity")}
        disabled={ro()}
        set={(v) => setF("rules", "sensitivity", v)}
      />
      <NumberField
        label={t("quality:loads.settings.warmup")}
        hint={t("quality:loads.settings.warmupHint")}
        value={f.rules.warmup}
        bad={errorOf(errors(), "warmup")}
        disabled={ro()}
        set={(v) => setF("rules", "warmup", v)}
      />
      <NumberField
        label={t("quality:loads.settings.band")}
        hint={t("quality:loads.settings.bandHint")}
        value={f.rules.band}
        bad={errorOf(errors(), "band")}
        disabled={ro()}
        set={(v) => setF("rules", "band", v)}
      />
      <label class="qd-check">
        <input
          type="checkbox"
          checked={f.rules.weekly}
          disabled={ro()}
          onChange={(e) => setF("rules", "weekly", e.currentTarget.checked)}
        />
        {t("quality:loads.settings.weekly")}
      </label>
      <ChoiceField
        label={t("quality:loads.settings.zero")}
        value={f.rules.zero}
        disabled={ro()}
        empty={t("quality:loads.settings.zeroBySeries")}
        hint={t("quality:loads.settings.zeroHint")}
        set={(v) => setF("rules", "zero", v)}
      />
      <label class="qd-check">
        <input
          type="checkbox"
          checked={f.mail}
          disabled={ro()}
          onChange={(e) => setF("mail", e.currentTarget.checked)}
        />
        {t("quality:loads.settings.mail")}
      </label>
      <label class="qd-check">
        <input
          type="checkbox"
          checked={f.bell}
          disabled={ro()}
          onChange={(e) => setF("bell", e.currentTarget.checked)}
        />
        {t("quality:loads.settings.bell")}
      </label>
    </div>
  );
};

/** Which other measures of a load are watched (a rise only). */
const MeasuresFields: Component<{
  f: SettingsForm;
  setF: SetStoreFunction<SettingsForm>;
  ro: boolean;
}> = (props) => (
  <div class="qd-form-options">
    <small class="qd-hint">{t("quality:loads.settings.measuresHint")}</small>
    <label class="qd-check">
      <input
        type="checkbox"
        checked={props.f.rejectedShare}
        disabled={props.ro}
        onChange={(e) => props.setF("rejectedShare", e.currentTarget.checked)}
      />
      {t("quality:loads.settings.rejectedShare")}
    </label>
    <label class="qd-check">
      <input
        type="checkbox"
        checked={props.f.duration}
        disabled={props.ro}
        onChange={(e) => props.setF("duration", e.currentTarget.checked)}
      />
      {t("quality:loads.settings.duration")}
    </label>
  </div>
);

/** A table's (or set's) own values, each empty to take the source's. */
const OverrideFields: Component<{
  o: OverrideForm;
  base: RulesForm;
  errors: FormError[];
  ro: boolean;
  manages: boolean;
  saving: boolean;
  set: (k: keyof OverrideForm, v: string) => void;
  remove: () => void;
}> = (props) => (
  <fieldset class="qd-fieldset qd-loads-override">
    <legend class="qd-mono">{props.o.table}</legend>
    <ChoiceField
      label={t("quality:loads.settings.enabled")}
      value={props.o.enabled}
      disabled={props.ro}
      set={(v) => props.set("enabled", v)}
    />
    <NumberField
      label={t("quality:loads.settings.sensitivity")}
      value={props.o.sensitivity}
      placeholder={props.base.sensitivity}
      bad={errorOf(props.errors, "sensitivity", props.o.table)}
      disabled={props.ro}
      set={(v) => props.set("sensitivity", v)}
    />
    <NumberField
      label={t("quality:loads.settings.warmup")}
      value={props.o.warmup}
      placeholder={props.base.warmup}
      bad={errorOf(props.errors, "warmup", props.o.table)}
      disabled={props.ro}
      set={(v) => props.set("warmup", v)}
    />
    <NumberField
      label={t("quality:loads.settings.band")}
      value={props.o.band}
      placeholder={props.base.band}
      bad={errorOf(props.errors, "band", props.o.table)}
      disabled={props.ro}
      set={(v) => props.set("band", v)}
    />
    <ChoiceField
      label={t("quality:loads.settings.weekly")}
      value={props.o.weekly}
      disabled={props.ro}
      set={(v) => props.set("weekly", v)}
    />
    <ChoiceField
      label={t("quality:loads.settings.zero")}
      value={props.o.zero}
      disabled={props.ro}
      set={(v) => props.set("zero", v)}
    />
    <Show when={props.manages}>
      <div class="qd-end">
        <button
          type="button"
          class="fk-btn fk-btn--sm"
          disabled={props.saving}
          onClick={() => props.remove()}
        >
          {t("quality:loads.settings.removeTable")}
        </button>
      </div>
    </Show>
  </fieldset>
);

/** Adds a table's own values, and saves. */
const SettingsFooter: Component<{
  known: string[];
  saving: boolean;
  add: (table: string) => void;
  save: () => void;
}> = (props) => {
  const [adding, setAdding] = createSignal("");
  return (
    <div class="qd-run">
      <Show when={props.known.length > 0}>
        <select
          aria-label={t("quality:loads.settings.addTable")}
          value={adding()}
          onChange={(e) => setAdding(e.currentTarget.value)}
        >
          <option value="">{t("quality:loads.settings.pickTable")}</option>
          <For each={props.known}>{(n) => <option value={n}>{n}</option>}</For>
        </select>
        <button
          type="button"
          class="fk-btn fk-btn--sm"
          disabled={!adding()}
          onClick={() => {
            props.add(adding());
            setAdding("");
          }}
        >
          {t("quality:loads.settings.addTable")}
        </button>
      </Show>
      <button
        type="button"
        class="fk-btn fk-btn--primary"
        disabled={props.saving}
        onClick={() => props.save()}
      >
        {t("quality:loads.settings.save")}
      </button>
    </div>
  );
};

/**
 * The source's settings (decision 0115): how its loads are judged, where a
 * load out of range is told, and a table's (or set's) own values. Written
 * to `catalog/sources/<source>.yaml` on `main`; read only without
 * `quality:ManageSources`.
 */
export const LoadsSettings: Component<{
  view: MonitoringView;
  onSaved: () => void;
}> = (props) => {
  const [f, setF] = createStore(toForm(props.view.settings));
  const [errors, setErrors] = createSignal<FormError[]>([]);
  const [saving, setSaving] = createSignal(false);
  const ro = () => !props.view.manages || saving();
  const known = () =>
    props.view.series.map((s) => s.table).filter((n) => !f.tables.some((o) => o.table === n));
  const setTable = (i: number, k: keyof OverrideForm, v: string) =>
    setF("tables", i, k, v as never);
  const save = async () => {
    const form = unwrap(f);
    const wrong = check(form);
    setErrors(wrong);
    if (wrong.length > 0) return;
    setSaving(true);
    try {
      await loadsApi.save(props.view.source, fromForm(form));
      notify(t("quality:loads.settings.saved"));
      props.onSaved();
    } catch (e) {
      const why = e instanceof QualityError ? (e.body as { error?: string })?.error : undefined;
      notify(t("quality:loads.settings.refused", { why: why ?? "" }), true);
    } finally {
      setSaving(false);
    }
  };
  return (
    <div class="card qd-loads-settings">
      <div class="qd-card-head">
        <h2>{t("quality:loads.settings.title")}</h2>
        <Show when={!props.view.written}>
          <small class="qd-hint">{t("quality:loads.settings.defaults")}</small>
        </Show>
      </div>
      <RulesFields f={f} setF={setF} errors={errors()} ro={ro()} />
      <h3 class="qd-loads-sub">{t("quality:loads.settings.measures")}</h3>
      <MeasuresFields f={f} setF={setF} ro={ro()} />
      <h3 class="qd-loads-sub">{t("quality:loads.settings.tables")}</h3>
      <Show
        when={f.tables.length > 0}
        fallback={<p class="qd-hint">{t("quality:loads.settings.noTables")}</p>}
      >
        <For each={f.tables}>
          {(o, i) => (
            <OverrideFields
              o={o}
              base={f.rules}
              errors={errors()}
              ro={ro()}
              manages={props.view.manages}
              saving={saving()}
              set={(k, v) => setTable(i(), k, v)}
              remove={() => setF("tables", (ts) => ts.filter((_, j) => j !== i()))}
            />
          )}
        </For>
      </Show>
      <Show when={errors().length > 0}>
        <p class="qd-error" role="alert">
          {t("quality:loads.settings.invalid")}
        </p>
      </Show>
      <Show when={props.view.manages}>
        <SettingsFooter
          known={known()}
          saving={saving()}
          add={(n) => setF("tables", (ts) => [...ts, newOverride(n)])}
          save={save}
        />
      </Show>
    </div>
  );
};
