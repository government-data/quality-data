/**
 * A files source's steps (decision 0114, amendment of 2026-12-24), worked
 * out from its page's state: where its files are (and whether that bucket
 * is ready), its files, its sets, the tables to map and the first cut.
 * Each step is done, or says what is missing; pure, the page renders it.
 */

import type { Overview, OverviewFile, OverviewSet } from "./setsApi";

/** A step done, or missing something (`need` names what). */
export type Step = { state: "done" } | { state: "missing"; need: string };

const done: Step = { state: "done" };
const missing = (need: string): Step => ({ state: "missing", need });

/**
 * The location: a lake bucket must be a data bucket marked for layers
 * (its datasets' layers go there); landing and external S3 need nothing.
 * Unknown (the core away) counts as ready: the map form says it again.
 */
export function locationStep(o: Overview): Step {
  if (o.location !== "lake") return done;
  if (o.layers === true) return done;
  if (o.data_bucket === false) return missing("data");
  if (o.layers === false) return preparing(o) ? missing("preparing") : missing("layers");
  return done;
}

/** The stages a layers bucket goes through, in order (the server's). */
export const LAYERS_STAGES = ["data", "layers", "queued", "catalogs"] as const;

/** A layers bucket on its way: the bar's share and the stage under way. */
export interface LayersBar {
  /** 0–100, the stages done of all of them. */
  percent: number;
  /** The stage under way (`queued` or `catalogs`). */
  stage: string;
  /** When its install last failed (the platform tries again by itself). */
  failedAt?: string;
}

/**
 * Whether the core marked the bucket for layers and the platform is
 * making its catalogs: marked, the install queued or under way, not done.
 */
function preparing(o: Overview): boolean {
  const p = o.layers_progress;
  return !!p && o.layers !== true && (p.stage === "queued" || p.stage === "catalogs");
}

/**
 * The bar of a bucket being prepared for layers (none when it is ready,
 * or not marked yet). `justMarked`: marked from this page a moment ago,
 * before the page's state says so: shown as waiting for the install.
 */
export function layersBar(o: Overview, justMarked = false): LayersBar | undefined {
  if (o.location !== "lake" || o.layers === true) return undefined;
  const p = o.layers_progress;
  if (p && preparing(o)) {
    const total = p.total || LAYERS_STAGES.length;
    return {
      percent: Math.round((100 * Math.min(p.done, total)) / total),
      stage: p.stage,
      ...(p.failed_at ? { failedAt: p.failed_at } : {}),
    };
  }
  if (!justMarked) return undefined;
  return { percent: 50, stage: "queued" };
}

const current = (o: Overview) => o.files.filter((f) => f.state === "current");

/** The files: at least one there. */
export function filesStep(o: Overview): Step {
  return current(o).length > 0 ? done : missing("none");
}

/**
 * The sets: at least one, every current file taken by exactly one, and no
 * changed file waiting for a decision.
 */
export function setsStep(o: Overview): Step {
  if (o.sets.length === 0) return missing("none");
  if (o.changed > 0) return missing("changed");
  if (o.several > 0) return missing("several");
  if (o.unmatched > 0) return missing("unmatched");
  return done;
}

/** The sets whose table no dataset maps yet. */
export const unmapped = (o: Overview): OverviewSet[] => o.sets.filter((s) => !s.datasets.length);

/** The tables: every set's table mapped by a dataset. */
export function tablesStep(o: Overview): Step {
  if (o.sets.length === 0) return missing("sets");
  return unmapped(o).length ? missing("unmapped") : done;
}

/** The datasets the source's sets feed, once each. */
export const datasetsOf = (o: Overview): string[] => [
  ...new Set(o.sets.flatMap((s) => s.datasets)),
];

/** The first cut: every dataset has one done (`states`: its newest cut's, by dataset). */
export function cutStep(o: Overview, states: ReadonlyMap<string, string | undefined>): Step {
  const ds = datasetsOf(o);
  if (!ds.length) return missing("tables");
  if (ds.some((d) => states.get(d) === "failed")) return missing("failed");
  return ds.every((d) => states.get(d) === "done") ? done : missing("pending");
}

/** A folder of the tree: its path, depth, and its files (here and below) by state. */
export interface Folder {
  path: string;
  depth: number;
  files: number;
  unmatched: number;
  changed: number;
}

/** A file's folder as the tree shows it: its landing folder, then its name's folders. */
function dirsOf(f: OverviewFile): string[] {
  const parts = f.name.split("/").slice(0, -1);
  const root = f.folder === "files" ? [] : [f.folder];
  const all = [...root, ...parts];
  return all.map((_, i) => all.slice(0, i + 1).join("/"));
}

/**
 * The current files' folders, each with its files counted (its sub-folders'
 * too), sorted so each comes before its own; files at the top are under "".
 */
export function folderTree(files: OverviewFile[]): Folder[] {
  const by = new Map<string, Folder>();
  const add = (path: string, f: OverviewFile) => {
    const depth = path === "" ? 0 : path.split("/").length;
    const at = by.get(path) ?? { path, depth, files: 0, unmatched: 0, changed: 0 };
    at.files += 1;
    at.unmatched += f.sets.length === 0 ? 1 : 0;
    at.changed += f.checks.some((c) => c.state === "changed") ? 1 : 0;
    by.set(path, at);
  };
  for (const f of files.filter((f) => f.state === "current")) {
    add("", f);
    for (const d of dirsOf(f)) add(d, f);
  }
  return [...by.values()].sort((a, b) => a.path.localeCompare(b.path));
}

/** The files a folder holds directly (not in its sub-folders): the
 * current ones, then those gone from the bucket (listed as gone, their
 * loaded rows kept). */
export const filesIn = (files: OverviewFile[], path: string): OverviewFile[] => {
  const here = files.filter((f) => (dirsOf(f).at(-1) ?? "") === path);
  return [...here.filter((f) => f.state === "current"), ...here.filter((f) => f.state === "gone")];
};

/** What changed in a file, as the server kept it. */
export interface Change {
  code: string;
  item?: string | null;
  columns?: string[];
  new_columns?: string[];
  /** New columns too: the columns whose values mostly fail their type. */
  drift?: string[];
}

/** A verdict's change, if it says one. */
export function changeOf(v: { change?: unknown }): Change | undefined {
  const c = v.change as Change | null | undefined;
  return c && typeof c.code === "string" ? c : undefined;
}

/** The files of `set` whose structure changed, waiting for a decision. */
export function changedIn(o: Overview, set: OverviewSet): { file: OverviewFile; change: Change }[] {
  const name = `${set.series}.${set.part}`;
  return o.files.flatMap((file) => {
    const v = file.checks.find((c) => c.set === name && c.state === "changed");
    const change = v && changeOf(v);
    return change && file.state === "current" ? [{ file, change }] : [];
  });
}

/** A set's or a dataset's name as the API takes it: lower case, letters, digits and `_`. */
export const validSetName = (s: string) => /^[a-z][a-z0-9_]{0,62}$/.test(s);

/**
 * The dataset a set's table becomes by default: its series and its part
 * (the sheet or record type) joined by `_`, without saying a word twice:
 * `redeban_ci` and `ci` give `redeban_ci`, not `redeban_ci_ci`; `ventas`
 * and `ventas_norte` give `ventas_norte`.
 */
export function datasetForSet(series: string, part: string): string {
  const words = (s: string) => s.split("_").filter(Boolean);
  const s = words(series);
  const p = words(part);
  const endsWith = (a: string[], b: string[]) =>
    b.length <= a.length && b.every((w, i) => a[a.length - b.length + i] === w);
  if (p.length === 0 || endsWith(s, p)) return series;
  if (s.length > 0 && p.length >= s.length && s.every((w, i) => p[i] === w)) return part;
  return `${series}_${part}`;
}
