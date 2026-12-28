import { Match, Show, Switch, type Component } from "solid-js";
import { toast } from "@knime-orchestador/feature-kit/ui";
import { QualityError, sourcesApi } from "./api";
import { fullName } from "./explorer";
import { t } from "./i18n";
import { loadOpenMaps, openMapsApi, type OpenMap } from "./mapOpen";
import { openNewTable } from "./mapForm/host";
import { loading, tableKey, watchMap } from "./mapWatch";
import { failureReason } from "./mapStage";
import { failText } from "./reason";
import { openMenu, type MenuItem } from "./TreeMenu";

/** Why an open map failed, in words: its reason and the engine's words. */
export const openFailure = (m: OpenMap): string =>
  failureReason({ error: m.error ?? "", detail: m.detail ?? undefined });

/** Opens the map form on a waiting proposal. */
export const reviewMap = (source: string, m: OpenMap) =>
  openNewTable({ job: m.job, dataset: m.dataset, source, table: m.table });

/** Asks for a failed map again: same table, same dataset; followed as a new one. */
export async function retryMap(source: string, m: OpenMap) {
  try {
    const out = await sourcesApi.map(source, m.table, m.dataset);
    const queued = t("quality:sources.map.queued", { dataset: out.dataset });
    watchMap(out.job, out.dataset, source, m.table, toast("info", queued, undefined, null));
  } catch (err) {
    const exists = err instanceof QualityError && err.status === 409;
    if (exists) toast("error", t("quality:sources.map.exists"));
    else toast("error", t("quality:sources.map.failed.map", { dataset: m.dataset }), failText(err));
  }
}

/** Puts aside a proposal or a failure; the table's mark goes. */
export async function discardMap(source: string, m: OpenMap) {
  try {
    await openMapsApi.discard(m.job);
    const said = m.stage === "failed" ? "discardedFailure" : "discarded";
    toast("success", t(`quality:mapOpen.${said}`, { dataset: m.dataset }));
  } catch (err) {
    toast("error", t("quality:mapOpen.discardRefused", { dataset: m.dataset }), failText(err));
  }
  await loadOpenMaps(source);
}

/** What may be done with an open map, for whoever may map its dataset. */
export function openMapMenu(source: string, m: OpenMap | undefined): MenuItem[] {
  if (!m?.manages) return [];
  if (m.stage === "sampled")
    return [
      { label: t("quality:mapOpen.review"), run: () => reviewMap(source, m) },
      { label: t("quality:mapOpen.discardProposal"), run: () => void discardMap(source, m) },
    ];
  if (m.stage === "failed")
    return [
      { label: t("quality:mapOpen.retry"), run: () => void retryMap(source, m) },
      { label: t("quality:mapOpen.discard"), run: () => void discardMap(source, m) },
    ];
  return [];
}

/** What a map's mark says on hover. */
export function stateText(m: OpenMap): string {
  const since = new Date(m.since).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  if (m.stage === "sampled") return t("quality:mapOpen.sampled", { dataset: m.dataset });
  if (m.stage === "failed")
    return t("quality:mapOpen.failed", { dataset: m.dataset, reason: openFailure(m) });
  return t(`quality:explorer.loading.${m.stage}`, { dataset: m.dataset, since });
}

/** A triangle (needs review) or a crossed circle (failed), 24×24, stroked. */
const Icon: Component<{ kind: "warning" | "error" }> = (props) => (
  <svg
    class={`qd-lint-icon qd-lint-icon--${props.kind}`}
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="2"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    <Switch>
      <Match when={props.kind === "warning"}>
        <path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3" />
        <path d="M12 9v4" />
        <path d="M12 17h.01" />
      </Match>
      <Match when={props.kind === "error"}>
        <circle cx="12" cy="12" r="10" />
        <path d="m15 9-6 6" />
        <path d="m9 9 6 6" />
      </Match>
    </Switch>
  </svg>
);

/**
 * A table's map, beside its name: a circle that turns while queued or
 * profiling; an amber triangle when its proposal needs review (a click
 * opens the form); a red circle when it failed (a click offers to retry
 * or discard). The map this page follows shows until the server's is
 * known.
 */
export const MapStateMark: Component<{
  /** None for the lake: nothing shown. */
  source?: string;
  open?: OpenMap;
  /** The table, in another database of the server (none: its own). */
  table: { schema: string; name: string };
  database?: string;
}> = (props) => {
  // The page's own maps are keyed as they were asked: `schema.table` or the full name.
  const live = () => {
    if (props.source === undefined) return undefined;
    const keys = [
      `${props.table.schema}.${props.table.name}`,
      fullName(props.table, props.database),
    ];
    return keys.map((k) => loading().get(tableKey(props.source!, k))).find((l) => l !== undefined);
  };
  const liveText = () => {
    const l = live();
    if (!l) return "";
    const since = l.since.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
    return t(`quality:explorer.loading.${l.at}`, { dataset: l.dataset, since });
  };
  const act = (e: MouseEvent, m: OpenMap) => {
    e.preventDefault();
    e.stopPropagation();
    if (m.stage === "sampled" && m.manages) reviewMap(props.source!, m);
    else openMenu(e, openMapMenu(props.source!, m));
  };
  const button = (m: OpenMap, kind: "warning" | "error") => (
    <button
      type="button"
      class={`qd-map-state qd-map-state--${kind}`}
      title={stateText(m)}
      aria-label={stateText(m)}
      onClick={(e) => act(e, m)}
    >
      <Icon kind={kind} />
    </button>
  );
  return (
    <Switch>
      <Match when={props.open?.stage === "sampled" && props.open}>
        {(m) => button(m(), "warning")}
      </Match>
      <Match when={props.open?.stage === "failed" && props.open}>
        {(m) => button(m(), "error")}
      </Match>
      <Match when={props.open}>
        {(m) => (
          <span
            class="qd-spinner"
            role="status"
            aria-label={stateText(m())}
            title={stateText(m())}
          />
        )}
      </Match>
      <Match when={live()}>
        <span class="qd-spinner" role="status" aria-label={liveText()} title={liveText()} />
      </Match>
    </Switch>
  );
};

/**
 * A table's open map in _Map tables_: «needs review» with _Review_, or
 * «failed» (its reason on hover) with _Retry_; `onLeave` closes the dialog
 * once the form opens.
 */
export const OpenMapNote: Component<{ source: string; open?: OpenMap; onLeave: () => void }> = (
  props,
) => (
  <Switch>
    <Match when={props.open?.stage === "sampled" && props.open}>
      {(m) => (
        <>
          <small class="qd-pill qd-pill--warning" title={stateText(m())}>
            {t("quality:mapOpen.needsReview")}
          </small>
          <Show when={m().manages}>
            <button
              type="button"
              class="fk-btn fk-btn--sm"
              onClick={(e) => {
                e.preventDefault();
                // Read before leaving: closing the dialog disposes this
                // <Match> and the dialog's own <Show>, whose accessors (the
                // map, and the source through props) then throw a stale
                // read, so the form never opened.
                const map = m();
                const source = props.source;
                props.onLeave();
                reviewMap(source, map);
              }}
            >
              {t("quality:mapOpen.reviewShort")}
            </button>
          </Show>
        </>
      )}
    </Match>
    <Match when={props.open?.stage === "failed" && props.open}>
      {(m) => (
        <small class="qd-pill qd-pill--error" title={stateText(m())}>
          {t("quality:mapOpen.failedPill")}
        </small>
      )}
    </Match>
  </Switch>
);
