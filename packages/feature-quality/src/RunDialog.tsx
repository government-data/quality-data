import {
  type Accessor,
  createEffect,
  createResource,
  createSignal,
  For,
  onCleanup,
  type Setter,
  Show,
  type Component,
} from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import { Modal, Status } from "@knime-orchestador/feature-kit/ui";
import { formatDateTime, formatNumber } from "@knime-orchestador/i18n";
import { cutsApi, may } from "./api";
import { CutFiles } from "./CutFiles";
import { CutFailure } from "./CutFailure";
import { waitWhen, waitWords } from "./cutWait";
import { allSchedules, scheduled, who } from "./explorerCache";
import { t } from "./i18n";
import { LoadFailed } from "./Notify";
import { AddSchedule, ScheduleItem } from "./ScheduleLeaves";
import { CopyButton } from "./RuleCode";
import { RUN_PIPELINE } from "./ruleTest";
import { runCut } from "./runCut";
import { cutsRefreshMs, setShown, shown, type RunTab } from "./runDialogState";
import { cutState } from "./schedules";
import { Tabs } from "./Tabs";

export { openRun, type RunTab } from "./runDialogState";

/**
 * _Run now_ at the head of a dataset's cuts, for whoever may run its
 * pipeline: today's cut, blocked or replaced as asked; what came of it
 * said in a toast.
 */
const RunNow: Component<{ dataset: string; onRun: () => void }> = (props) => {
  const [rerun, setRerun] = createSignal<"block" | "replace">("block");
  const run = async () => {
    await runCut(props.dataset, rerun());
    props.onRun();
  };
  return (
    <div class="qd-run">
      <select
        aria-label={t("quality:cuts.rerun")}
        value={rerun()}
        onChange={(e) => setRerun(e.currentTarget.value as "block" | "replace")}
      >
        <option value="block">{t("quality:cuts.rerunBlock")}</option>
        <option value="replace">{t("quality:cuts.rerunReplace")}</option>
      </select>{" "}
      <button type="button" class="fk-btn fk-btn--sm fk-btn--primary" onClick={() => void run()}>
        {t("quality:cuts.runNow")}
      </button>
    </div>
  );
};

/**
 * A resource's storage that reconciles each new answer into the last one by
 * `key`, so rows whose item did not change keep their place and children.
 */
function reconciledBy(key: string) {
  return <T,>(init: T | undefined): [Accessor<T | undefined>, Setter<T | undefined>] => {
    const [box, setBox] = createStore<{ value: T | undefined }>({ value: init });
    const set = (v: unknown) => {
      const next =
        typeof v === "function" ? (v as (p: T | undefined) => T | undefined)(box.value) : v;
      setBox("value", reconcile(next as T | undefined, { key }));
      return box.value;
    };
    return [() => box.value, set as Setter<T | undefined>];
  };
}

/** A dataset's cuts, newest first: _Run now_, then each date, its state and its records. */
const Cuts: Component<{ dataset: string }> = (props) => {
  // Kept in a store reconciled by date: a refresh keeps each cut's row (and its files) in place.
  const [cuts, { refetch }] = createResource(() => props.dataset, cutsApi.list, {
    storage: reconciledBy("cut"),
  });
  const [me] = createResource(who);
  // The list is read again while open: every 10 s while a cut is under way (a wait, a step or
  // an end shows without reopening), every 30 s otherwise (a cut started elsewhere shows), not
  // while the page is hidden, and at once when it is shown again.
  const [hidden, setHidden] = createSignal(document.hidden);
  const onVisibility = () => {
    setHidden(document.hidden);
    if (!document.hidden) void refetch();
  };
  document.addEventListener("visibilitychange", onVisibility);
  onCleanup(() => document.removeEventListener("visibilitychange", onVisibility));
  createEffect(() => {
    const ms = cutsRefreshMs(cuts.latest, hidden());
    if (ms === undefined || cuts.loading) return;
    const timer = setTimeout(() => void refetch(), ms);
    onCleanup(() => clearTimeout(timer));
  });
  return (
    <>
      <Show when={may(me(), RUN_PIPELINE)}>
        <RunNow dataset={props.dataset} onRun={() => void refetch()} />
      </Show>
      <LoadFailed when={cuts.error} />
      <ul class="qd-run-list">
        <For each={cuts()} fallback={<li class="qd-hint">{t("quality:cuts.empty")}</li>}>
          {(cut) => (
            <li class="qd-cut-item">
              <div class="qd-cut-item__head">
                <span class="fk-num">{cut.cut}</span>{" "}
                <Status {...cutState(cut.wait ? "waiting" : cut.state)} />
                <Show when={cut.records != null}>
                  <small class="qd-hint">
                    {t("quality:explorer.records", {
                      n: formatNumber(cut.records ?? 0),
                      count: cut.records ?? 0,
                    })}
                  </small>
                </Show>
                <Show when={cut.request_id}>
                  {(id) => (
                    <small class="qd-hint qd-cut-item__ref">
                      {t("quality:cuts.reference")}: <code class="qd-mono">{id()}</code>{" "}
                      <CopyButton text={id()} title={t("quality:cuts.referenceCopy")} />
                    </small>
                  )}
                </Show>
              </div>
              <Show when={cut.wait}>
                {(w) => (
                  <p class="qd-cut-wait" role="status">
                    <strong>{waitWords(w())}</strong>{" "}
                    <small class="qd-hint">{waitWhen(w(), (iso) => formatDateTime(iso))}</small>
                  </p>
                )}
              </Show>
              <Show when={cut.failed_at}>
                <CutFailure cut={cut} />
              </Show>
              <CutFiles dataset={props.dataset} cut={cut.cut} />
            </li>
          )}
        </For>
      </ul>
    </>
  );
};

/** A dataset's schedules, each to edit or remove, and _+_ to add one. */
const Schedules: Component<{ dataset: string }> = (props) => {
  const [schedules] = createResource(scheduled, allSchedules);
  const mine = () => (schedules() ?? []).filter((s) => s.dataset === props.dataset);
  return (
    <>
      <div class="qd-run">
        <AddSchedule dataset={props.dataset} />{" "}
        <span class="qd-hint">{t("quality:explorer.addSchedule", { dataset: props.dataset })}</span>
      </div>
      <LoadFailed when={schedules.error} />
      <ul class="qd-run-list">
        <For each={mine()} fallback={<li class="qd-hint">{t("quality:schedules.empty")}</li>}>
          {(s) => <ScheduleItem schedule={s} />}
        </For>
      </ul>
    </>
  );
};

/**
 * A dataset's runs (decision 0049, point 2), opened from its menu in the
 * tree: its cuts with _Run now_, and its schedules, a tab each.
 */
export const RunHost: Component = () => (
  <Show when={shown()} keyed>
    {(s) => {
      const [tab, setTab] = createSignal<RunTab>(s.tab);
      return (
        <Modal
          open
          title={t("quality:explorer.runsOf", { dataset: s.dataset })}
          onClose={() => setShown(undefined)}
        >
          <Tabs
            tabs={[
              { id: "cuts", label: t("quality:explorer.cuts") },
              { id: "schedules", label: t("quality:explorer.schedules") },
            ]}
            current={tab()}
            onChoose={(id) => setTab(id as RunTab)}
          />
          <div class="qd-run-panel" role="tabpanel">
            <Show when={tab() === "cuts"} fallback={<Schedules dataset={s.dataset} />}>
              <Cuts dataset={s.dataset} />
            </Show>
          </div>
        </Modal>
      );
    }}
  </Show>
);
