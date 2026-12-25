import { createSignal, For, Show, type Component } from "solid-js";
import { ConfirmDialog } from "@knime-orchestador/feature-kit/ui";
import { changedIn, validSetName, type Change } from "./filesFlow";
import { changeSentence } from "./cutFailure";
import { refusalOf } from "./filesApi";
import { listingsChanged } from "./explorerCache";
import { t } from "./i18n";
import { codeSentence, refusedWith, withSupport } from "./reason";
import { datasetsOf, reasonOf, setsApi, type Overview, type OverviewSet } from "./setsApi";

/** What changed in a file, in words. */
export function changeText(c: Change): string {
  return changeSentence(c.code, c.columns ?? [], c.item);
}

/** A refusal of a set's action, in words, with the server's words and the request id. */
function refusalText(e: unknown): string {
  const code = refusalOf(e);
  if (code === "set_in_use")
    return withSupport(
      t("quality:flow.sets.refused.set_in_use", { datasets: datasetsOf(e).join(", ") }),
      e,
    );
  if (code === "cannot_accept") {
    const why = reasonOf(e);
    const reason = why
      ? (codeSentence(why) ?? t("quality:reason.unknown", { code: why }))
      : t("quality:reason.unavailable");
    return withSupport(t("quality:flow.sets.refused.cannot_accept", { reason }), e);
  }
  return refusedWith("quality:flow.sets.refused", e);
}

/** A set's changed files, each accepted (a new version) or discarded. */
const Changed: Component<{
  o: Overview;
  set: OverviewSet;
  manages: boolean;
  act: (run: () => Promise<unknown>) => void;
  source: string;
}> = (props) => (
  <Show when={changedIn(props.o, props.set).length}>
    <ul class="qd-flow-changed">
      <For each={changedIn(props.o, props.set)}>
        {(c) => (
          <li>
            <span class="qd-pill qd-pill--error">{t("quality:flow.files.verdict.changed")}</span>{" "}
            <span class="qd-mono qd-wrap">{c.file.name}</span>: {changeText(c.change)}{" "}
            <Show when={props.manages}>
              <button
                type="button"
                class="fk-btn fk-btn--sm fk-btn--primary"
                onClick={() =>
                  props.act(() => setsApi.accept(props.source, props.set, c.file.name))
                }
              >
                {t("quality:flow.sets.accept")}
              </button>{" "}
              <button
                type="button"
                class="fk-btn fk-btn--sm"
                onClick={() =>
                  props.act(() => setsApi.discard(props.source, props.set, c.file.name))
                }
              >
                {t("quality:flow.sets.discard")}
              </button>
            </Show>
          </li>
        )}
      </For>
    </ul>
  </Show>
);

/** A set's name changed in place. */
const Rename: Component<{
  set: OverviewSet;
  act: (run: () => Promise<unknown>) => void;
  source: string;
  onDone: () => void;
}> = (props) => {
  const [to, setTo] = createSignal(props.set.series);
  return (
    <form
      class="qd-files-row"
      onSubmit={(e) => {
        e.preventDefault();
        props.act(async () => {
          await setsApi.rename(props.source, props.set, to());
          props.onDone();
        });
      }}
    >
      <label>
        {t("quality:flow.sets.newName")}{" "}
        <input class="qd-mono" value={to()} onInput={(e) => setTo(e.currentTarget.value)} />
      </label>{" "}
      <button type="submit" class="fk-btn fk-btn--sm" disabled={!validSetName(to())}>
        {t("quality:flow.sets.rename")}
      </button>
    </form>
  );
};

/** What a cut does with a changed file, and when the set's datasets are cut. */
const SetOptions: Component<{
  set: OverviewSet;
  source: string;
  act: (run: () => Promise<unknown>) => void;
}> = (props) => {
  const s = () => props.set;
  const act = (run: () => Promise<unknown>) => props.act(run);
  return (
    <>
      <label>
        {t("quality:flow.sets.onChange")}{" "}
        <select
          value={s().on_change}
          onChange={(e) =>
            act(() => setsApi.onChange(props.source, s(), e.currentTarget.value as "skip" | "stop"))
          }
        >
          <option value="skip">{t("quality:flow.sets.skip")}</option>
          <option value="stop">{t("quality:flow.sets.stop")}</option>
        </select>
      </label>{" "}
      <label>
        {t("quality:flow.sets.onArrival")}{" "}
        <select
          value={s().on_arrival}
          onChange={(e) =>
            act(() =>
              setsApi.onArrival(props.source, s(), e.currentTarget.value as "schedule" | "arrival"),
            )
          }
        >
          <option value="schedule">{t("quality:flow.sets.bySchedule")}</option>
          <option value="arrival">{t("quality:flow.sets.byArrival")}</option>
        </select>
      </label>
    </>
  );
};

/**
 * A set (decision 0114, amendment of 2026-12-24): its pattern, its format's
 * version, its files by verdict, what a cut does with a changed file (skip
 * it, or stop the cut), when its datasets are cut (their schedules, or a
 * file's arrival), the datasets mapping it; renamed or deleted (both
 * refused while a dataset maps it), its changed files decided.
 */
export const SetRow: Component<{
  set: OverviewSet;
  o: Overview;
  source: string;
  manages: boolean;
  again: () => void;
}> = (props) => {
  const [failed, setFailed] = createSignal<string>();
  const [renaming, setRenaming] = createSignal(false);
  const [deleting, setDeleting] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const act = (run: () => Promise<unknown>) => {
    setFailed(undefined);
    setBusy(true);
    run()
      .then(() => {
        listingsChanged();
        props.again();
      })
      .catch((e: unknown) => setFailed(refusalText(e)))
      .finally(() => setBusy(false));
  };
  const s = () => props.set;
  return (
    <div class="qd-flow-set" aria-busy={busy()}>
      <p>
        <strong class="qd-mono">
          {s().series === s().part ? s().series : `${s().series}.${s().part}`}
        </strong>{" "}
        <small class="qd-hint">
          {t("quality:flow.sets.summary", {
            pattern: s().pattern || "*",
            version: s().version,
            count: s().files,
            columns: s().columns.length,
          })}
        </small>{" "}
        <Show when={s().changed}>
          <small class="qd-pill qd-pill--error">
            {t("quality:flow.sets.changedCount", { count: s().changed })}
          </small>
        </Show>{" "}
        <Show when={s().discarded}>
          <small class="qd-pill">
            {t("quality:flow.sets.discardedCount", { count: s().discarded })}
          </small>
        </Show>
      </p>
      <p class="qd-hint">
        <Show when={s().datasets.length} fallback={t("quality:flow.sets.notMapped")}>
          {t("quality:flow.sets.mappedBy", { datasets: s().datasets.join(", ") })}
        </Show>
      </p>
      <Show when={props.manages}>
        <div class="qd-files-row">
          <SetOptions set={s()} source={props.source} act={act} />{" "}
          <button type="button" class="fk-btn fk-btn--sm" onClick={() => setRenaming((r) => !r)}>
            {t("quality:flow.sets.rename")}
          </button>{" "}
          <button type="button" class="fk-btn fk-btn--sm" onClick={() => setDeleting(true)}>
            {t("quality:common.delete")}
          </button>
        </div>
      </Show>
      <Show when={renaming()}>
        <Rename set={s()} act={act} source={props.source} onDone={() => setRenaming(false)} />
      </Show>
      <Changed o={props.o} set={s()} manages={props.manages} act={act} source={props.source} />
      <Show when={failed()}>{(text) => <p class="qd-error">{text()}</p>}</Show>
      <ConfirmDialog
        open={deleting()}
        title={t("quality:flow.sets.deleteTitle", { set: s().series })}
        message={t("quality:flow.sets.deleteConfirm")}
        onCancel={() => setDeleting(false)}
        onConfirm={() => {
          setDeleting(false);
          act(() => setsApi.remove(props.source, s()));
        }}
      />
    </div>
  );
};
