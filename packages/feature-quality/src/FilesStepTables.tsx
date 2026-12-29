import {
  createEffect,
  createResource,
  createSignal,
  For,
  on,
  Show,
  type Component,
} from "solid-js";
import { A } from "@solidjs/router";
import { toast } from "@knime-orchestador/feature-kit/ui";
import { QualityError, sourcesApi } from "./api";
import { datasetForSet, unmapped, validSetName } from "./filesFlow";
import { refusalOf } from "./filesApi";
import { mappings } from "./explorerCache";
import { t } from "./i18n";
import { discardMap, openFailure, retryMap, reviewMap } from "./MapState";
import { openMapsApi, type OpenMap } from "./mapOpen";
import { watchMap } from "./mapWatch";
import { failedTo } from "./reason";
import type { Rights } from "./SourceFilesPage";
import { setsApi, type Overview, type OverviewSet } from "./setsApi";

/** A set's table as the source lists it (schema: its series, table: its part). */
export const tableOf = (s: OverviewSet) => `${s.series}.${s.part}`;

/** The dataset a set's table becomes by default. */
const datasetFor = (s: OverviewSet) => datasetForSet(s.series, s.part);

/** Refusals that mean the location is still getting ready, not a fault. */
const NOT_READY = new Set([
  "waits_for_data_bucket",
  "not_a_data_bucket",
  "gold_not_installed",
  "bucket_not_layers",
  "source_listing",
  "lake_moving",
]);

/** A set's table not mapped yet: its open map, or a dataset name and _Map_. */
const ToMap: Component<{
  set: OverviewSet;
  source: string;
  open?: OpenMap;
  maps: boolean;
  ready: boolean;
  again: () => void;
}> = (props) => {
  const [dataset, setDataset] = createSignal(datasetFor(props.set));
  const [busy, setBusy] = createSignal(false);
  const [failed, setFailed] = createSignal<string>();
  const map = async () => {
    setFailed(undefined);
    // The location not ready (its bucket's layers still being made): said
    // here, not a button that does nothing.
    if (!props.ready) {
      setFailed(t("quality:flow.tables.notReady"));
      return;
    }
    setBusy(true);
    try {
      // Its newest file converted first: the map profiles its table.
      await setsApi.sample(props.source, props.set);
      const table = tableOf(props.set);
      const out = await sourcesApi.map(props.source, table, dataset());
      const queued = t("quality:sources.map.queued", { dataset: out.dataset });
      watchMap(out.job, out.dataset, props.source, table, toast("info", queued, undefined, null));
      props.again();
    } catch (e) {
      const exists = e instanceof QualityError && e.status === 409;
      const code = refusalOf(e) ?? "unavailable";
      setFailed(
        exists
          ? t("quality:sources.map.exists")
          : NOT_READY.has(code)
            ? t("quality:flow.tables.notReadyYet")
            : failedTo(t("quality:sources.map.failed.map", { dataset: dataset() }), e),
      );
    } finally {
      setBusy(false);
    }
  };
  return (
    <li>
      <span class="qd-mono">{tableOf(props.set)}</span>{" "}
      <Show
        when={props.open}
        fallback={
          <Show when={props.maps}>
            <label>
              {t("quality:flow.tables.dataset")}{" "}
              <input
                class="qd-mono"
                value={dataset()}
                onInput={(e) => setDataset(e.currentTarget.value)}
              />
            </label>{" "}
            <button
              type="button"
              class="fk-btn fk-btn--sm fk-btn--primary"
              disabled={busy() || !validSetName(dataset())}
              title={props.ready ? undefined : t("quality:flow.tables.notReady")}
              onClick={() => void map()}
            >
              {busy() ? t("quality:flow.tables.mapping") : t("quality:flow.tables.map")}
            </button>
          </Show>
        }
      >
        {(m) => <OpenState m={m()} source={props.source} again={props.again} />}
      </Show>
      <Show when={failed()}>{(text) => <p class="qd-error">{text()}</p>}</Show>
    </li>
  );
};

/** A map on its way, waiting for review, or failed: what may be done with it. */
const OpenState: Component<{ m: OpenMap; source: string; again: () => void }> = (props) => (
  <>
    <small class="qd-pill">
      {t(`quality:flow.tables.stage.${props.m.stage}`, { dataset: props.m.dataset })}
    </small>{" "}
    <Show when={props.m.manages && props.m.stage === "sampled"}>
      <button
        type="button"
        class="fk-btn fk-btn--sm fk-btn--primary"
        onClick={() => reviewMap(props.source, props.m)}
      >
        {t("quality:flow.tables.review")}
      </button>{" "}
    </Show>
    <Show when={props.m.manages && props.m.stage === "failed"}>
      <small class="qd-hint">{openFailure(props.m)}</small>{" "}
      <button
        type="button"
        class="fk-btn fk-btn--sm"
        onClick={() => void retryMap(props.source, props.m).then(props.again)}
      >
        {t("quality:mapOpen.retry")}
      </button>{" "}
    </Show>
    <Show when={props.m.manages && (props.m.stage === "sampled" || props.m.stage === "failed")}>
      <button
        type="button"
        class="fk-btn fk-btn--sm"
        onClick={() => void discardMap(props.source, props.m).then(props.again)}
      >
        {t("quality:mapOpen.discard")}
      </button>
    </Show>
  </>
);

/**
 * Step 4, the tables (decision 0114, amendment of 2026-12-24): each set's
 * table mapped as a dataset. _Map_ converts the set's newest file (its
 * table then has rows to profile) and asks for the map; its proposal opens
 * the map form, where the fields, the key and how its files load are set
 * together. A dataset already mapping a set is named.
 */
export const FilesStepTables: Component<{
  o: Overview;
  source: string;
  rights: Rights;
  ready: boolean;
  again: () => void;
}> = (props) => {
  const [maps] = createResource(
    () => [props.source, props.o, mappings()] as const,
    ([s]) => openMapsApi.list(s).catch(() => []),
  );
  // A map published from the form (or any mapping changed here): the sets
  // and their open maps asked again at once, not at the page's next round,
  // so a published table leaves «Revisar y publicar».
  createEffect(on(mappings, () => props.again(), { defer: true }));
  const openOf = (s: OverviewSet) =>
    (maps() ?? []).find(
      (m) => m.schema.toLowerCase() === s.series && m.name.toLowerCase() === s.part,
    );
  return (
    <>
      <Show when={!props.ready}>
        <p class="qd-hint">{t("quality:flow.tables.notReady")}</p>
      </Show>
      <ul class="qd-run-list">
        <For each={unmapped(props.o)}>
          {(s) => (
            <ToMap
              set={s}
              source={props.source}
              open={openOf(s)}
              maps={props.rights.maps}
              ready={props.ready}
              again={props.again}
            />
          )}
        </For>
        <For each={props.o.sets.filter((s) => s.datasets.length)}>
          {(s) => (
            <li>
              <span class="qd-mono">{tableOf(s)}</span> →{" "}
              <A
                href={`/quality/table?source=${encodeURIComponent(props.source)}&schema=${s.series}&table=${s.part}`}
              >
                {s.datasets.join(", ")}
              </A>
            </li>
          )}
        </For>
      </ul>
      <p class="qd-hint">{t("quality:flow.tables.hint")}</p>
    </>
  );
};
