/**
 * A files source's page as tabs, one per step (decision 0114, amendment of
 * 2026-12-24): each tab's state and which tab opens first. Pure; the page
 * renders it and keeps the chosen tab in the address (`?tab=`).
 */

import { createSignal } from "solid-js";
import { cutStep, filesStep, locationStep, setsStep, tablesStep, type Step } from "./filesFlow";
import type { Overview } from "./setsApi";

/** The tabs in order, by the id the address carries. */
export const FLOW_TABS = ["ubicacion", "archivos", "conjuntos", "tablas", "publicar"] as const;
export type FlowTab = (typeof FLOW_TABS)[number];

/** The step's key in the texts (`quality:flow.<key>.…`). */
export const TEXT_KEY: Record<FlowTab, string> = {
  ubicacion: "location",
  archivos: "files",
  conjuntos: "sets",
  tablas: "tables",
  publicar: "cut",
};

/**
 * A tab's state: done; needing someone's action here; or waiting (an
 * earlier step must be done first, or the cuts are on their way).
 */
export type TabStatus = "done" | "attention" | "waiting";

export interface TabState {
  id: FlowTab;
  step: Step;
  status: TabStatus;
  /** The earlier tab this one waits for, when it waits for one. */
  after?: FlowTab;
}

/** What each step's missing `need` waits for, when it is an earlier step. */
const WAITS_FOR: Partial<Record<FlowTab, Record<string, FlowTab>>> = {
  conjuntos: { none: "archivos" },
  tablas: { sets: "conjuntos" },
  publicar: { tables: "tablas" },
};

function stateOf(id: FlowTab, step: Step, all: Map<FlowTab, Step>): TabState {
  if (step.state === "done") return { id, step, status: "done" };
  const after = WAITS_FOR[id]?.[step.need];
  // Sets with no files: they wait for the files only while there are none.
  if (after && all.get(after)?.state !== "done") return { id, step, status: "waiting", after };
  if (id === "conjuntos" && step.need === "none") return { id, step, status: "attention" };
  if (after) return { id, step, status: "waiting", after };
  // A first cut on its way needs nobody's action; a failed one does.
  if (id === "publicar" && step.need === "pending") return { id, step, status: "waiting" };
  // A bucket the platform is preparing for layers needs nobody's action.
  if (id === "ubicacion" && step.need === "preparing") return { id, step, status: "waiting" };
  return { id, step, status: "attention" };
}

/** Every tab's state, in order (`cuts`: each dataset's newest cut's state). */
export function flowTabs(o: Overview, cuts: ReadonlyMap<string, string | undefined>): TabState[] {
  const steps = new Map<FlowTab, Step>([
    ["ubicacion", locationStep(o)],
    ["archivos", filesStep(o)],
    ["conjuntos", setsStep(o)],
    ["tablas", tablesStep(o)],
    ["publicar", cutStep(o, cuts)],
  ]);
  return FLOW_TABS.map((id) => stateOf(id, steps.get(id)!, steps));
}

/**
 * The tab opened when the address names none: the first that needs
 * someone's action, else the first not done, else the last (the cuts).
 */
export function defaultTab(tabs: TabState[]): FlowTab {
  return (
    tabs.find((t) => t.status === "attention")?.id ??
    tabs.find((t) => t.status !== "done")?.id ??
    "publicar"
  );
}

/** The tab the address asks for, if it is one. */
export const tabFrom = (asked: string | undefined): FlowTab | undefined =>
  FLOW_TABS.find((id) => id === asked);

/** The tab shown: the one the address names, else the default. */
export const chosenTab = (asked: string | undefined, tabs: TabState[]): FlowTab =>
  tabFrom(asked) ?? defaultTab(tabs);

/** A files source's page, at one of its tabs when named. */
export const filesPagePath = (source: string, tab?: FlowTab) =>
  `/quality/sources/${encodeURIComponent(source)}/files${tab ? `?tab=${tab}` : ""}`;

/** A tab another part of the page (or another page) asks the page to show. */
const [asked, setAsked] = createSignal<FlowTab>();
export const askedTab = asked;
export const askTab = (tab: FlowTab | undefined) => setAsked(tab);
