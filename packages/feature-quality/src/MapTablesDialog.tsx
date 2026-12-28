import { createResource, createSignal, For, onCleanup, Show, type Component } from "solid-js";
import { formatNumber } from "@knime-orchestador/i18n";
import { useNavigate } from "@solidjs/router";
import { Modal, toast } from "@knime-orchestador/feature-kit/ui";
import { QualityError, sourcesApi, type DatasetOut } from "./api";
import { sourceSchemas, withDatasets } from "./explorer";
import { reveal } from "./explorerCache";
import { ListingStatus } from "./ListingStatus";
import { filesWithoutTables } from "./filesApi";
import { FilesMapHint } from "./FilesMapHint";
import { startSet } from "./FilesStepSets";
import { filesPagePath } from "./filesTabs";
import { defaultName, mapRows, nameProblems, type MapRow, type NameProblem } from "./mapTables";
import { loading, tableKey, watchMap } from "./mapWatch";
import { loadOpenMaps, openMapOf } from "./mapOpen";
import { OpenMapNote } from "./MapState";
import type { MenuItem } from "./TreeMenu";
import { t } from "./i18n";
import { failedTo, failText } from "./reason";
import { LoadFailed } from "./Notify";
import { onItsWay } from "./sources";

/** How often a listing on its way is asked again. */
const POLL_MS = 2000;

/** A database (or one of its schemas) of a source whose tables are offered to map. */
export interface MapTablesAt {
  source: string;
  /** The database its tables are named in (0108): the source's own, or another of its server. */
  database?: string;
  /** Another database of the server, listed apart; none: the source's own listing. */
  other?: string;
  /** Only this schema's tables. */
  schema?: string;
  /** The datasets of that database, to mark the tables they read. */
  datasets: DatasetOut[];
  /** Every dataset, whose names a new one may not take. */
  every: DatasetOut[];
  /** A files source (decision 0114): what the person may do with its files. */
  files?: { manages: boolean; lands: boolean };
}

const [at, setAt] = createSignal<MapTablesAt>();

/** _Map tables_ in a database's or schema's menu, for whoever may map (`quality:ManageDatasets`). */
export const mapTablesMenu = (place: MapTablesAt): MenuItem[] => [
  { label: t("quality:mapTables.action"), run: () => setAt(place) },
];

/** The dialog, once in the explorer. */
export const MapTablesHost: Component = () => (
  <Show when={at()}>{(a) => <MapTablesDialog at={a()} onClose={() => setAt(undefined)} />}</Show>
);

/** Why a picked table was not asked for, in words. */
/** A map refused by the server: why, in words. */
interface Refused {
  why: string;
}

/** What is wrong with a picked table: its name, or the server's refusal. */
type Problem = NameProblem | Refused;

const problemText = (p: Problem) =>
  typeof p === "string" ? t(`quality:mapTables.name.${p}`) : p.why;

/** A database's listing for the dialog: asked for when it never was, followed while on its way. */
function useListing(at: () => MapTablesAt) {
  const [listing, { refetch }] = createResource(at, (a) => sourcesApi.tables(a.source, a.other));
  const [refused, setRefused] = createSignal<string>();
  let asked = false;
  const listAgain = async () => {
    asked = true;
    setRefused(undefined);
    try {
      await sourcesApi.listTables(at().source, at().other);
      void refetch();
    } catch (err) {
      setRefused(failText(err));
    }
  };
  const timer = setInterval(() => {
    const l = listing();
    // Never listed: listed now, once.
    if (l?.state === "none" && !asked) void listAgain();
    else if (onItsWay(l)) void refetch();
  }, POLL_MS);
  onCleanup(() => clearInterval(timer));
  return { listing, refused };
}

/** A picked table: the dataset it becomes. */
interface Picked {
  ref: string;
  dataset: string;
}

/** Asks for each picked table's map, one after another; what was refused, by `ref`. */
async function mapAll(source: string, picked: Picked[]) {
  const left = new Map<string, Problem>();
  for (const p of picked) {
    try {
      const out = await sourcesApi.map(source, p.ref, p.dataset);
      const queued = t("quality:sources.map.queued", { dataset: out.dataset });
      const shown = toast("info", queued, undefined, null);
      watchMap(out.job, out.dataset, source, p.ref, shown);
    } catch (err) {
      const exists = err instanceof QualityError && err.status === 409;
      left.set(
        p.ref,
        exists
          ? "taken"
          : { why: failedTo(t("quality:sources.map.failed.map", { dataset: p.dataset }), err) },
      );
    }
  }
  return left;
}

/** A table of the dialog: ticked to map, the dataset it becomes; one mapped names its dataset. */
const TableRow: Component<{
  row: MapRow;
  /** Its schema is the dialog's: its name alone. */
  bare: boolean;
  source: string;
  /** Another database of the server; none: the source's own. */
  other?: string;
  pick?: Picked;
  problem?: Problem;
  busy: boolean;
  onToggle: (on: boolean) => void;
  onRename: (dataset: string) => void;
  onClose: () => void;
}> = (props) => {
  const open = () => openMapOf(props.source, props.other, props.row.schema, props.row.name);
  const stage = () => open()?.stage;
  const inCourse = () =>
    loading().has(tableKey(props.source, props.row.ref)) ||
    stage() === "queued" ||
    stage() === "mapping";
  return (
    <li>
      <label class="qd-map-tables__row">
        <input
          type="checkbox"
          // A proposal waiting is reviewed, not asked again; a failed map may be.
          disabled={
            !!props.row.datasets.length || inCourse() || stage() === "sampled" || props.busy
          }
          checked={!!props.pick}
          onChange={(e) => props.onToggle(e.currentTarget.checked)}
        />
        <span class="qd-mono">
          {props.bare ? props.row.name : `${props.row.schema}.${props.row.name}`}
        </span>
        <small>
          {t("quality:sources.tables.columns", {
            count: props.row.columns,
            n: formatNumber(props.row.columns),
          })}
        </small>
        <Show when={inCourse()}>
          <small class="qd-pill">{t("quality:mapTables.inCourse")}</small>
        </Show>
        <OpenMapNote source={props.source} open={open()} onLeave={props.onClose} />
        <For each={props.row.datasets}>
          {(name) => (
            <button
              type="button"
              class="qd-link qd-tree-goto"
              title={t("quality:explorer.openDataset", { name })}
              onClick={() => {
                reveal(name);
                props.onClose();
              }}
            >
              {t("quality:mapTables.mappedAs", { dataset: name })}
            </button>
          )}
        </For>
      </label>
      <Show when={props.pick}>
        {(p) => (
          <div class="qd-map-tables__name">
            <span>{t("quality:sources.map.dataset")}</span>
            <input
              class="qd-mono"
              autocomplete="off"
              aria-label={t("quality:mapTables.datasetOf", { table: props.row.ref })}
              value={p().dataset}
              disabled={props.busy}
              onInput={(e) => props.onRename(e.currentTarget.value.trim())}
            />
            <Show when={props.problem}>
              {(why) => <small class="qd-error">{problemText(why())}</small>}
            </Show>
          </div>
        )}
      </Show>
    </li>
  );
};

/**
 * A files source with no table yet (decision 0114): why, and the way to its
 * files: its page's Sets tab, the file to confirm opened there.
 */
const FilesHint: Component<{
  at: MapTablesAt;
  listing: Parameters<typeof filesWithoutTables>[1];
  onClose: () => void;
}> = (props) => {
  const navigate = useNavigate();
  return (
    <Show when={props.at.files && filesWithoutTables("files", props.listing)}>
      <FilesMapHint
        source={props.at.source}
        manages={!!props.at.files?.manages}
        onOpenFiles={(detect) => {
          // Read before closing: the dialog's props are gone once it is.
          const { source } = props.at;
          props.onClose();
          navigate(filesPagePath(source, detect ? "conjuntos" : "archivos"));
          if (detect) startSet(detect);
        }}
      />
    </Show>
  );
};

/** The tables picked, by `ref`, with the dataset each becomes, in the order picked; and those refused. */
function usePicks() {
  const [picked, setPicked] = createSignal<Picked[]>([]);
  const [failed, setFailed] = createSignal<Map<string, Problem>>(new Map());
  const toggle = (row: MapRow, on: boolean) =>
    setPicked((all) =>
      on
        ? [...all, { ref: row.ref, dataset: defaultName(row) }]
        : all.filter((p) => p.ref !== row.ref),
    );
  const rename = (ref: string, dataset: string) => {
    setPicked((all) => all.map((p) => (p.ref === ref ? { ...p, dataset } : p)));
    setFailed((all) => {
      const left = new Map(all);
      left.delete(ref);
      return left;
    });
  };

  return { picked, setPicked, failed, setFailed, toggle, rename };
}

/**
 * A database's or schema's tables to map (decisions 0042, 0053, 0111): its
 * listing (asked for when it never was), each table read by a dataset marked
 * with it; those picked, each with the dataset it becomes, are profiled one
 * after another, and a toast per table offers its map form.
 */
const MapTablesDialog: Component<{ at: MapTablesAt; onClose: () => void }> = (props) => {
  const { listing, refused } = useListing(() => props.at);
  void loadOpenMaps(props.at.source);
  const [query, setQuery] = createSignal("");
  const rows = (): MapRow[] => {
    const l = listing();
    if (!l) return [];
    const schemas = withDatasets(
      sourceSchemas(props.at.source, l, props.at.datasets),
      props.at.source,
      props.at.datasets,
    );
    return mapRows(schemas, props.at.database, props.at.schema, query());
  };
  const { picked, setPicked, failed, setFailed, toggle, rename } = usePicks();
  const [busy, setBusy] = createSignal(false);
  const problems = () => nameProblems(picked(), props.at.every);
  const pickOf = (row: MapRow) => picked().find((p) => p.ref === row.ref);

  const ask = async (e: Event) => {
    e.preventDefault();
    if (problems().size || !picked().length) return;
    setBusy(true);
    const left = await mapAll(props.at.source, picked());
    setBusy(false);
    if (!left.size) return props.onClose();
    setPicked((all) => all.filter((p) => left.has(p.ref)));
    setFailed(left);
  };

  const where = () =>
    [props.at.database, props.at.schema].filter(Boolean).join(".") || props.at.source;

  return (
    <Modal open title={t("quality:mapTables.title", { where: where() })} onClose={props.onClose}>
      <form class="qd-form" onSubmit={(e) => void ask(e)}>
        <p class="qd-hint">{t("quality:mapTables.body")}</p>
        <LoadFailed when={listing.error} />
        <Show when={listing()}>{(l) => <ListingStatus listing={l()} />}</Show>
        <Show when={refused()}>
          {(why) => (
            <p class="qd-error">
              {t("quality:sources.tables.refused")} {why()}
            </p>
          )}
        </Show>
        <FilesHint at={props.at} listing={listing()} onClose={props.onClose} />
        <label class="qd-field">
          <span>{t("quality:sources.tables.search")}</span>
          <input
            class="qd-mono"
            type="search"
            autocomplete="off"
            value={query()}
            onInput={(e) => setQuery(e.currentTarget.value)}
          />
        </label>
        <ul class="qd-table-list qd-map-tables">
          <For
            each={rows()}
            fallback={
              <li class="qd-hint">
                {onItsWay(listing())
                  ? "…"
                  : // A files source with no table says why above, not "no table matches".
                    props.at.files && filesWithoutTables("files", listing())
                    ? ""
                    : t("quality:sources.tables.noMatch")}
              </li>
            }
          >
            {(row) => (
              <TableRow
                row={row}
                bare={!!props.at.schema}
                source={props.at.source}
                other={props.at.other}
                pick={pickOf(row)}
                problem={problems().get(row.ref) ?? failed().get(row.ref)}
                busy={busy()}
                onToggle={(on) => toggle(row, on)}
                onRename={(d) => rename(row.ref, d)}
                onClose={props.onClose}
              />
            )}
          </For>
        </ul>
        <div class="qd-actions">
          <button type="button" class="fk-btn" onClick={props.onClose}>
            {t("quality:common.cancel")}
          </button>
          <button
            type="submit"
            class="fk-btn fk-btn--primary"
            disabled={busy() || !picked().length || problems().size > 0}
          >
            {t("quality:mapTables.submit", { count: picked().length })}
          </button>
        </div>
      </form>
    </Modal>
  );
};
