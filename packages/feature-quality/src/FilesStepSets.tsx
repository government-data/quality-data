import { createResource, createSignal, For, Show, type Component } from "solid-js";
import { filesApi, type Detected } from "./filesApi";
import { refusedWith } from "./reason";
import { askTab } from "./filesTabs";
import { listingsChanged } from "./explorerCache";
import { SetRow } from "./FilesSetRow";
import { LayoutEditor } from "./LayoutEditor";
import { t } from "./i18n";
import type { Rights } from "./SourceFilesPage";
import { setsApi, type Overview, type ProposedSet } from "./setsApi";

/** A file whose format is being confirmed for a new set, with the names proposed for it. */
interface Starting {
  folder: string;
  name: string;
  series?: string;
  pattern?: string;
}

const [starting, setStarting] = createSignal<Starting>();

/**
 * Starts a set from a file (a file no set takes, or a proposed set's
 * sample): the page shows its Sets tab, scrolled to the format to confirm.
 */
export const startSet = (s: Starting) => {
  setStarting(s);
  askTab("conjuntos");
  setTimeout(
    () => document.getElementById("qd-flow-new-set")?.scrollIntoView({ behavior: "smooth" }),
    50,
  );
};

/** The format guessed from the file, the proposed names put in its suggestion. */
const NewSet: Component<{ source: string; at: Starting; onSaved: () => void }> = (props) => {
  const [guess] = createResource(
    () => props.at,
    async (a): Promise<Detected> => {
      const d = await filesApi.detect(props.source, a.folder, a.name);
      if (!a.series) return d;
      const suggestion = { ...d.suggestion, series: a.series, part: a.series };
      return { ...d, suggestion: { ...suggestion, pattern: a.pattern ?? d.suggestion.pattern } };
    },
  );
  return (
    <div class="qd-flow-new-set">
      <h3>{t("quality:flow.sets.newTitle", { file: props.at.name })}</h3>
      <Show when={guess.error}>
        <p class="qd-error">{refusedWith("quality:files.refused", guess.error)}</p>
      </Show>
      <Show
        when={guess()}
        keyed
        fallback={
          <>
            <p class="qd-hint">{t("quality:files.rereading")}</p>
            <div class="qd-end">
              <button type="button" class="fk-btn" onClick={() => setStarting(undefined)}>
                {t("quality:common.cancel")}
              </button>
            </div>
          </>
        }
      >
        {(g) => (
          <LayoutEditor
            source={props.source}
            folder={props.at.folder}
            file={props.at.name}
            guess={g}
            onSaved={props.onSaved}
            onCancel={() => setStarting(undefined)}
          />
        )}
      </Show>
    </div>
  );
};

/** The sets proposed for the files no set takes: one per sub-folder, or by name. */
const Proposals: Component<{ list: ProposedSet[]; manages: boolean }> = (props) => (
  <Show when={props.list.length}>
    <h3>{t("quality:flow.sets.proposed")}</h3>
    <p class="qd-hint">{t("quality:flow.sets.proposedHint")}</p>
    <ul class="qd-run-list">
      <For each={props.list}>
        {(p) => (
          <li>
            <span class="qd-mono">{p.series}</span>{" "}
            <small class="qd-hint">
              {t("quality:flow.sets.proposal", {
                pattern: p.pattern,
                count: p.files.length,
                sample: p.sample.split("/").at(-1),
              })}
            </small>{" "}
            <Show when={props.manages}>
              <button
                type="button"
                class="fk-btn fk-btn--sm fk-btn--primary"
                onClick={() =>
                  startSet({
                    folder: p.folder,
                    name: p.sample,
                    series: p.series,
                    pattern: p.pattern,
                  })
                }
              >
                {t("quality:flow.sets.confirmFormat")}
              </button>
            </Show>
          </li>
        )}
      </For>
    </ul>
  </Show>
);

/**
 * Step 3, the sets (decision 0114, amendment of 2026-12-24): each set is a
 * folder or name pattern whose files share one format, confirmed once on a
 * sample; new matching files join by themselves. A file whose structure
 * changed waits for a decision (accept: a new version of the format; or
 * discard). Sets are proposed for the files no set takes.
 */
export const FilesStepSets: Component<{
  o: Overview;
  source: string;
  rights: Rights;
  again: () => void;
}> = (props) => {
  const free = () => props.o.unmatched;
  const [proposed, { refetch }] = createResource(
    () => [props.source, free(), props.o.sets.length] as const,
    ([s]) => setsApi.proposal(s).catch(() => []),
  );
  const saved = () => {
    setStarting(undefined);
    listingsChanged();
    void refetch();
    props.again();
  };
  return (
    <>
      <Show when={props.o.sets.length && props.rights.manages}>
        <p class="qd-hint">
          {t("quality:flow.sets.exportHint")}{" "}
          <a
            class="fk-btn fk-btn--sm"
            href={`/quality/api/quality/sources/${encodeURIComponent(props.source)}/layouts/export`}
            download={`formatos-${props.source}.zip`}
          >
            {t("quality:flow.sets.export")}
          </a>
        </p>
      </Show>
      <Show
        when={props.o.sets.length}
        fallback={<p class="qd-hint">{t("quality:flow.sets.none")}</p>}
      >
        <For each={props.o.sets}>
          {(s) => (
            <SetRow
              set={s}
              o={props.o}
              source={props.source}
              manages={props.rights.manages}
              again={props.again}
            />
          )}
        </For>
      </Show>
      <Show when={props.o.unmatched}>
        <p class="qd-error">{t("quality:flow.sets.unmatched", { count: props.o.unmatched })}</p>
      </Show>
      <Show when={props.o.several}>
        <p class="qd-error">{t("quality:flow.sets.several", { count: props.o.several })}</p>
      </Show>
      <Proposals list={proposed() ?? []} manages={props.rights.manages} />
      <div id="qd-flow-new-set">
        <Show when={starting()} keyed>
          {(a) => <NewSet source={props.source} at={a} onSaved={saved} />}
        </Show>
      </div>
    </>
  );
};
