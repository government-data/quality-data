import { createResource, For, Show, type Accessor, type Component } from "solid-js";
import { formatNumber } from "@knime-orchestador/i18n";
import { cutsApi, type CutOut } from "./api";
import { CutFiles } from "./CutFiles";
import { datasetsOf } from "./filesFlow";
import { failureText, failureWords } from "./cutFailure";
import { t } from "./i18n";
import { runCut } from "./runCut";
import { openRun } from "./runDialogState";
import type { Rights } from "./SourceFilesPage";
import type { Overview } from "./setsApi";

/** A dataset's newest cut, if it has one. */
const newest = (cuts: CutOut[]): CutOut | undefined =>
  [...cuts].sort((a, b) => b.cut.localeCompare(a.cut) || b.run - a.run)[0];

/**
 * The newest cut of each dataset the source's sets feed, asked again with
 * the page; and its state by dataset, for the step's mark.
 */
export function useCutStates(o: Accessor<Overview | undefined>) {
  const [cuts, { refetch }] = createResource(
    () => {
      const ov = o();
      return ov ? datasetsOf(ov).join("\n") : undefined;
    },
    async (joined) => {
      const ds = joined ? joined.split("\n") : [];
      const all = await Promise.all(
        ds.map(async (d) => [d, newest(await cutsApi.list(d).catch(() => []))] as const),
      );
      return new Map(all);
    },
  );
  const states = () =>
    new Map(
      [...(cuts.latest ?? new Map<string, CutOut | undefined>())].map(([d, c]) => [d, c?.state]),
    );
  return [states, () => void refetch(), cuts] as const;
}

/** A dataset's newest cut: its date, state, rows, why it failed, and the files it read. */
const DatasetCut: Component<{ dataset: string; cut?: CutOut; runs: boolean }> = (props) => (
  <li>
    <strong class="qd-mono">{props.dataset}</strong>{" "}
    <Show when={props.cut} fallback={<small class="qd-hint">{t("quality:flow.cut.none")}</small>}>
      {(c) => (
        <>
          <small
            class="qd-pill"
            classList={{
              "qd-pill--error": c().state === "failed",
            }}
          >
            {t(`quality:flow.cut.state.${c().state}`, { cut: c().cut, defaultValue: c().state })}
          </small>{" "}
          <Show when={c().records != null}>
            <small class="qd-hint">
              {t("quality:flow.cut.records", {
                n: formatNumber(c().records ?? 0),
                count: c().records ?? 0,
              })}
            </small>
          </Show>{" "}
          <button
            type="button"
            class="fk-btn fk-btn--sm"
            onClick={() => openRun(props.dataset, "cuts")}
          >
            {t("quality:flow.cut.open")}
          </button>
          <Show when={c().state === "failed" && c().error}>
            <p class="qd-error qd-wrap">{failureText(c(), failureWords(c()))}</p>
            <Show when={failureWords(c()).detail}>
              {(d) => <p class="qd-hint qd-wrap">{d()}</p>}
            </Show>
          </Show>
          <CutFiles dataset={props.dataset} cut={c().cut} />
        </>
      )}
    </Show>{" "}
    <Show
      when={props.runs && props.cut?.state !== "extracting" && props.cut?.state !== "evaluating"}
    >
      <button
        type="button"
        class="fk-btn fk-btn--sm"
        onClick={() => void runCut(props.dataset, "block")}
      >
        {t("quality:flow.cut.run")}
      </button>
    </Show>
  </li>
);

/**
 * Step 5, the first cut (decision 0114, amendment of 2026-12-24): publishing
 * a table's map opens its first cut; here each dataset's newest cut, its
 * state, and per file what was read, loaded and rejected, and the files
 * held out because their structure changed.
 */
export const FilesStepCut: Component<{
  o: Overview;
  rights: Rights;
  cuts: Accessor<ReadonlyMap<string, CutOut | undefined> | undefined>;
}> = (props) => (
  <Show
    when={datasetsOf(props.o).length}
    fallback={<p class="qd-hint">{t("quality:flow.cut.noTables")}</p>}
  >
    <ul class="qd-run-list">
      <For each={datasetsOf(props.o)}>
        {(d) => <DatasetCut dataset={d} cut={props.cuts()?.get(d)} runs={props.rights.maps} />}
      </For>
    </ul>
  </Show>
);
