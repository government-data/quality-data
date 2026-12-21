import { createMemo, createResource, createSignal, Show, type Component } from "solid-js";
import { A } from "@solidjs/router";
import { buildDraftKey, useDraft, type DraftHandle } from "@knime-orchestador/feature-kit";
import { DraftOffer, Modal } from "@knime-orchestador/feature-kit/ui";
import { QualityError, rulesApi, schedulesApi, type DatasetOut, type ScheduleOut } from "./api";
import { propertiesPath } from "./explorer";
import { loadText } from "./loadText";
import { t } from "./i18n";
import { scheduleBody, type ScheduleForm as Form } from "./schedules";
import { describeWhen } from "./trigger";
import { knownMe, who } from "./explorerCache";
import { newWhen, problemOf, triggerOf, whenOf, type When } from "./triggerForm";
import { WhenFields, type SetWhen } from "./WhenFields";

const REFUSALS = [
  "fields",
  "cron",
  "trigger",
  "timezone",
  "never_fires",
  "fires",
  "rerun",
  "kind",
  "dataset",
  "unknown_dataset",
];

type Set = <K extends keyof Form>(key: K, value: Form[K]) => void;

/** What a schedule fires: a cut, and what to do if it is there; or a job. */
const FiresFields: Component<{ form: Form; set: Set }> = (props) => (
  <>
    <label class="qd-field">
      <span>{t("quality:schedules.form.fires")}</span>
      <select
        value={props.form.fires}
        onChange={(ev) => props.set("fires", ev.currentTarget.value as Form["fires"])}
      >
        <option value="cut">{t("quality:schedules.fires.cut")}</option>
        <option value="job">{t("quality:schedules.fires.job")}</option>
      </select>
    </label>
    <Show
      when={props.form.fires === "cut"}
      fallback={
        <label class="qd-field">
          <span>{t("quality:schedules.form.kind")}</span>
          <select
            value={props.form.kind}
            onChange={(ev) => props.set("kind", ev.currentTarget.value as Form["kind"])}
          >
            <option value="maintain">{t("quality:schedules.kind.maintain")}</option>
            <option value="map">{t("quality:schedules.kind.map")}</option>
          </select>
        </label>
      }
    >
      <label class="qd-field">
        <span>{t("quality:schedules.form.rerun")}</span>
        <select
          value={props.form.rerun}
          onChange={(ev) => props.set("rerun", ev.currentTarget.value as Form["rerun"])}
        >
          <option value="block">{t("quality:cuts.rerunBlock")}</option>
          <option value="replace">{t("quality:cuts.rerunReplace")}</option>
        </select>
      </label>
    </Show>
  </>
);

/**
 * How the dataset's cuts load (decision 0109): changed in the table's
 * properties, not per schedule; every schedule of the dataset loads the
 * same way.
 */
const LoadHint: Component<{ dataset?: DatasetOut; onClose: () => void }> = (props) => {
  return (
    <Show when={props.dataset}>
      {(d) => (
        <p class="qd-hint">
          {t("quality:schedules.form.load")}: {loadText(d().load)}
          <Show when={d().load.reload}>
            {(every) => <> · {t(`quality:explorer.props.reload.${every()}`)}</>}
          </Show>
          <Show when={d().from}>
            {(from) => (
              <>
                {" "}
                <A
                  class="qd-link"
                  href={propertiesPath({
                    source: from().source,
                    database: from().database ?? undefined,
                    schema: from().schema ?? "",
                    table: from().table,
                  })}
                  onClick={props.onClose}
                >
                  {t("quality:schedules.form.changeLoad")}
                </A>
              </>
            )}
          </Show>
        </p>
      )}
    </Show>
  );
};

/**
 * What was chosen and not saved survives the session's end (`useDraft`):
 * the schedule's when and what it fires. Counted from once a new
 * schedule's zone is the platform's (`ready`).
 */
function scheduleDraft(
  key: string,
  ready: () => boolean,
  when: () => When,
  form: () => Form,
  put: (when: When, form: Form) => void,
  onClose: () => void,
): { draft: DraftHandle; cancel: () => void } {
  const draft = useDraft(key, () => ({ when: when(), form: form() }), {
    ready,
    restore: (kept) => {
      const w = kept.when as Partial<When> | undefined;
      const f = kept.form as Partial<Form> | undefined;
      // The dataset is the node's it is opened from, never the draft's.
      put({ ...when(), ...w }, { ...form(), ...f, dataset: form().dataset });
    },
  });
  const cancel = () => {
    void draft.done();
    onClose();
  };
  return { draft, cancel };
}

/**
 * A schedule's form (decision 0035), as `knime-orchestador`'s: when it
 * fires (once, daily, weekly, monthly from a start, or a cron; a random
 * delay, repetition, expiry), said in words as it is chosen, and what it
 * fires: a dataset's cut (block or replace one that is there) or a job
 * with no cut (map, maintain).
 */
export const ScheduleForm: Component<{
  /** The dataset of the tree's node it is opened from: never chosen here. */
  dataset: string;
  editing?: ScheduleOut;
  onClose: () => void;
  onSaved: () => void;
}> = (props) => {
  const e = props.editing;
  const zone = knownMe()?.platform_timezone;
  const [when, setWhen] = createSignal<When>(e ? whenOf(e) : newWhen(new Date(), zone));
  const [form, setForm] = createSignal<Form>({
    cron: "",
    timezone: "",
    enabled: e?.enabled ?? true,
    fires: e?.fires === "job" ? "job" : "cut",
    dataset: props.dataset,
    rerun: e?.rerun === "replace" ? "replace" : "block",
    kind: e?.kind === "map" ? "map" : "maintain",
  });
  const [refusal, setRefusal] = createSignal<string>();
  const set: Set = (key, value) => setForm({ ...form(), [key]: value });
  const setW: SetWhen = (key, value) => setWhen({ ...when(), [key]: value });
  // A new schedule takes the platform's zone once it is known, unless one
  // was chosen meanwhile.
  const [ready, setReady] = createSignal(!!e || !!zone);
  if (!e && !zone) {
    const first = when().timezone;
    void who()
      .then((m) => {
        if (m.platform_timezone && when().timezone === first) setW("timezone", m.platform_timezone);
      })
      .catch(() => undefined)
      .finally(() => setReady(true));
  }
  const { draft, cancel } = scheduleDraft(
    buildDraftKey("/quality/schedules", "schedule", e ? e.id : `new.${props.dataset}`),
    ready,
    when,
    form,
    (w, f) => (setWhen(w), setForm(f)),
    () => props.onClose(),
  );
  const trigger = createMemo(() => triggerOf(when()));
  const problem = createMemo(() => problemOf(when()));
  const summary = () => problem() ?? describeWhen({ cron: when().cron.trim(), trigger: trigger() });

  const save = async (ev: Event) => {
    ev.preventDefault();
    if (problem()) return;
    setRefusal(undefined);
    try {
      const w = when();
      const body = scheduleBody({
        ...form(),
        cron: w.cron,
        timezone: w.timezone,
        trigger: trigger(),
      });
      await (e ? schedulesApi.update(e.id, body) : schedulesApi.create(body));
      await draft.done();
      props.onSaved();
    } catch (err) {
      const code =
        err instanceof QualityError ? (err.body as { error?: string })?.error : undefined;
      setRefusal(
        t(`quality:schedules.refusal.${code && REFUSALS.includes(code) ? code : "other"}`),
      );
    }
  };

  const [loaded] = createResource(
    () => props.dataset,
    async (name) => (await rulesApi.datasets()).find((d) => d.name === name),
  );
  return (
    <Modal open title={e ? describeWhen(e) : t("quality:schedules.new")} onClose={props.onClose}>
      <form class="qd-form qd-sched" onSubmit={(ev) => void save(ev)}>
        <DraftOffer draft={draft} />
        <WhenFields when={when()} set={setW} />
        <p class="qd-hint">
          {t("quality:schedules.form.dataset")}: <span class="qd-mono">{props.dataset}</span>
        </p>
        <FiresFields form={form()} set={set} />
        <Show when={form().fires === "cut"}>
          <LoadHint dataset={loaded()} onClose={props.onClose} />
        </Show>
        <label class="qd-check">
          <input
            type="checkbox"
            checked={form().enabled}
            onChange={(ev) => set("enabled", ev.currentTarget.checked)}
          />
          <span>{t("quality:schedules.form.enabled")}</span>
        </label>
        <Show when={refusal()}>{(r) => <p class="qd-error">{r()}</p>}</Show>
        <div class="qd-actions">
          <span class="qd-sched__summary" classList={{ "qd-sched__summary--bad": !!problem() }}>
            {summary()}
          </span>
          <button type="button" class="fk-btn" onClick={cancel}>
            {t("quality:common.cancel")}
          </button>
          <button type="submit" class="fk-btn fk-btn--primary" disabled={!!problem()}>
            {t("quality:common.save")}
          </button>
        </div>
      </form>
    </Modal>
  );
};
