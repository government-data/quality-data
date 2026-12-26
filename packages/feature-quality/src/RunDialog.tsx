import { createResource, createSignal, For, Show, type Component } from "solid-js";
import { Modal, Status } from "@knime-orchestador/feature-kit/ui";
import { formatNumber } from "@knime-orchestador/i18n";
import { cutsApi, may } from "./api";
import { CutFiles } from "./CutFiles";
import { failureText, failureWords } from "./cutFailure";
import { allSchedules, scheduled, who } from "./explorerCache";
import { t } from "./i18n";
import { LoadFailed } from "./Notify";
import { AddSchedule, ScheduleItem } from "./ScheduleLeaves";
import { RUN_PIPELINE } from "./ruleTest";
import { runCut } from "./runCut";
import { setShown, shown, type RunTab } from "./runDialogState";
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

/** A dataset's cuts, newest first: _Run now_, then each date, its state and its records. */
const Cuts: Component<{ dataset: string }> = (props) => {
  const [cuts, { refetch }] = createResource(() => props.dataset, cutsApi.list);
  const [me] = createResource(who);
  return (
    <>
      <Show when={may(me(), RUN_PIPELINE)}>
        <RunNow dataset={props.dataset} onRun={() => void refetch()} />
      </Show>
      <LoadFailed when={cuts.error} />
      <ul class="qd-run-list">
        <For each={cuts()} fallback={<li class="qd-hint">{t("quality:cuts.empty")}</li>}>
          {(cut) => (
            <li>
              <span class="fk-num">{cut.cut}</span> <Status {...cutState(cut.state)} />{" "}
              <Show when={cut.records != null}>
                <small class="qd-hint">
                  {t("quality:explorer.records", {
                    n: formatNumber(cut.records ?? 0),
                    count: cut.records ?? 0,
                  })}
                </small>
              </Show>{" "}
              <Show when={cut.failed_at}>
                {(at) => (
                  <small class="qd-error" title={cut.error ?? undefined}>
                    {t(`quality:cuts.failedAt.${at()}`)}
                    {cut.error ? `: ${failureText(cut, failureWords(cut))}` : ""}
                  </small>
                )}
              </Show>
              <CutFiles dataset={props.dataset} cut={cut.cut} />
              <Show when={failureWords(cut).detail}>
                {(detail) => (
                  <div class="qd-hint qd-run-detail">
                    {t("quality:cuts.engineSaid", { message: detail() })}
                  </div>
                )}
              </Show>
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
