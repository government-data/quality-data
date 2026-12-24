import { describe, expect, it } from "vitest";
import {
  changedIn,
  cutStep,
  filesIn,
  filesStep,
  folderTree,
  locationStep,
  setsStep,
  tablesStep,
} from "./filesFlow";
import type { Overview, OverviewFile, OverviewSet } from "./setsApi";

const file = (name: string, sets: string[] = [], changed = false): OverviewFile => ({
  folder: "files",
  name,
  size: 1,
  state: "current",
  landed_at: "2026-12-24T00:00:00Z",
  sets,
  checks: changed
    ? [
        {
          set: sets[0]!,
          name,
          sha256: "x",
          state: "changed",
          change: { code: "source_column_gone", columns: ["B"] } as never,
        },
      ]
    : [],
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
  uploads: false,
  files: [],
  sets: [],
  unmatched: 0,
  several: 0,
  changed: 0,
  unchecked: 0,
  ...o,
});

describe("a files source's steps", () => {
  it("a lake bucket must be a data bucket marked for layers", () => {
    expect(locationStep(overview({ data_bucket: false, layers: false }))).toEqual({
      state: "missing",
      need: "data",
    });
    expect(locationStep(overview({ data_bucket: true, layers: false }))).toEqual({
      state: "missing",
      need: "layers",
    });
    expect(locationStep(overview({ data_bucket: true, layers: true })).state).toBe("done");
    expect(locationStep(overview({ location: "landing" })).state).toBe("done");
  });

  it("sets are done when every file is in one and none changed", () => {
    expect(filesStep(overview({})).state).toBe("missing");
    expect(setsStep(overview({ sets: [set("a")], unmatched: 2 }))).toEqual({
      state: "missing",
      need: "unmatched",
    });
    expect(setsStep(overview({ sets: [set("a")], changed: 1, unmatched: 2 }))).toEqual({
      state: "missing",
      need: "changed",
    });
    expect(setsStep(overview({ sets: [set("a")] })).state).toBe("done");
  });

  it("tables and the first cut follow the sets' datasets", () => {
    const o = overview({ sets: [set("a", ["ventas"]), set("b")] });
    expect(tablesStep(o)).toEqual({ state: "missing", need: "unmapped" });
    const mapped = overview({ sets: [set("a", ["ventas"])] });
    expect(tablesStep(mapped).state).toBe("done");
    expect(cutStep(mapped, new Map([["ventas", "running"]]))).toEqual({
      state: "missing",
      need: "pending",
    });
    expect(cutStep(mapped, new Map([["ventas", "done"]])).state).toBe("done");
    expect(cutStep(overview({}), new Map())).toEqual({ state: "missing", need: "tables" });
  });

  it("folders count the files below them", () => {
    const files = [
      file("data/x/1.csv", ["x.x"]),
      file("data/x/2.csv"),
      file("data/y/3.csv", ["y.y"], true),
    ];
    const tree = folderTree(files);
    expect(tree.map((f) => [f.path, f.depth, f.files, f.unmatched, f.changed])).toEqual([
      ["", 0, 3, 1, 1],
      ["data", 1, 3, 1, 1],
      ["data/x", 2, 2, 1, 0],
      ["data/y", 2, 1, 0, 1],
    ]);
    expect(filesIn(files, "data/x").map((f) => f.name)).toEqual(["data/x/1.csv", "data/x/2.csv"]);
    expect(filesIn(files, "data")).toEqual([]);
  });

  it("a file gone from the bucket is listed after the current ones, not counted", () => {
    const gone = { ...file("data/x/0.csv", ["x.x"]), state: "gone" };
    const files = [gone, file("data/x/1.csv", ["x.x"])];
    expect(folderTree(files).map((f) => f.files)).toEqual([1, 1, 1]);
    expect(filesIn(files, "data/x").map((f) => [f.name, f.state])).toEqual([
      ["data/x/1.csv", "current"],
      ["data/x/0.csv", "gone"],
    ]);
  });

  it("a set's changed files with what changed", () => {
    const o = overview({ files: [file("y/3.csv", ["y.y"], true), file("y/4.csv", ["y.y"])] });
    const c = changedIn(o, set("y"));
    expect(c.map((x) => [x.file.name, x.change.code, x.change.columns])).toEqual([
      ["y/3.csv", "source_column_gone", ["B"]],
    ]);
  });
});
