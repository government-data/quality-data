import { describe, expect, it } from "vitest";
import { chosenTab, defaultTab, flowTabs, tabFrom } from "./filesTabs";
import type { Overview, OverviewFile, OverviewSet } from "./setsApi";

const file = (name: string, sets: string[] = []): OverviewFile => ({
  folder: "files",
  metadata: {},
  controls: [],
  name,
  size: 1,
  state: "current",
  landed_at: "2026-12-24T00:00:00Z",
  sets,
  checks: [],
});

const set = (series: string, datasets: string[] = []): OverviewSet => ({
  series,
  part: series,
  folder: "files",
  pattern: `${series}/*`,
  on_change: "skip",
  on_arrival: "schedule",
  version: 1,
  versions: 1,
  columns: ["a"],
  files: 1,
  matches: 1,
  changed: 0,
  accepted: 0,
  discarded: 0,
  unchecked: 0,
  datasets,
});

const overview = (o: Partial<Overview>): Overview => ({
  location: "lake",
  data_bucket: true,
  layers: true,
  uploads: false,
  files: [],
  sets: [],
  unmatched: 0,
  several: 0,
  changed: 0,
  unchecked: 0,
  ...o,
});

const none = new Map<string, string | undefined>();
const statuses = (o: Overview, cuts = none) => flowTabs(o, cuts).map((t) => t.status);

describe("a files source's tabs", () => {
  it("a bucket being prepared for layers waits; one not marked needs action", () => {
    const tabs = flowTabs(
      overview({ layers: false, layers_progress: { stage: "catalogs", done: 3, total: 4 } }),
      none,
    );
    expect(tabs[0]!.status).toBe("waiting");
    expect(flowTabs(overview({ layers: false }), none)[0]!.status).toBe("attention");
  });

  it("a new source: its location and files need action, the rest waits", () => {
    const o = overview({ layers: false });
    expect(statuses(o)).toEqual(["attention", "attention", "waiting", "waiting", "waiting"]);
    const tabs = flowTabs(o, none);
    expect(tabs[2]!.after).toBe("archivos");
    expect(tabs[3]!.after).toBe("conjuntos");
    expect(tabs[4]!.after).toBe("tablas");
    expect(defaultTab(tabs)).toBe("ubicacion");
  });

  it("files there and no set: the sets need action and open first", () => {
    const o = overview({ files: [file("a/x.csv")], unmatched: 1 });
    expect(statuses(o)).toEqual(["done", "done", "attention", "waiting", "waiting"]);
    expect(defaultTab(flowTabs(o, none))).toBe("conjuntos");
  });

  it("a set not mapped: the tables open first", () => {
    const o = overview({ files: [file("a/x.csv", ["a.a"])], sets: [set("a")] });
    expect(statuses(o)).toEqual(["done", "done", "done", "attention", "waiting"]);
    expect(defaultTab(flowTabs(o, none))).toBe("tablas");
  });

  it("a changed file brings the sets back first", () => {
    const o = overview({ files: [file("a/x.csv", ["a.a"])], sets: [set("a", ["a"])], changed: 1 });
    expect(defaultTab(flowTabs(o, new Map([["a", "done"]])))).toBe("conjuntos");
  });

  it("a cut on its way waits; a failed one needs action; all done opens the cuts", () => {
    const o = overview({ files: [file("a/x.csv", ["a.a"])], sets: [set("a", ["a"])] });
    expect(statuses(o, new Map([["a", "extracting"]])).at(-1)).toBe("waiting");
    expect(defaultTab(flowTabs(o, new Map([["a", "extracting"]])))).toBe("publicar");
    expect(statuses(o, new Map([["a", "failed"]])).at(-1)).toBe("attention");
    expect(statuses(o, new Map([["a", "done"]]))).toEqual(Array(5).fill("done"));
    expect(defaultTab(flowTabs(o, new Map([["a", "done"]])))).toBe("publicar");
  });

  it("the address's tab wins when it is one; otherwise the default", () => {
    const tabs = flowTabs(overview({ layers: false }), none);
    expect(tabFrom("conjuntos")).toBe("conjuntos");
    expect(tabFrom("sets")).toBeUndefined();
    expect(chosenTab("tablas", tabs)).toBe("tablas");
    expect(chosenTab("nope", tabs)).toBe("ubicacion");
    expect(chosenTab(undefined, tabs)).toBe("ubicacion");
  });
});
