import { describe, expect, it } from "vitest";
import { sourceDashboard } from "./biLink";
import {
  boardFor,
  checkedShare,
  lastChecked,
  settling,
  type SourceDashboardItem,
} from "./sourceDashboardApi";

const list: SourceDashboardItem[] = [
  { source: "sqlserver", state: "ready", datasets: ["asesores", "clientes"] },
  { source: "agencias", state: "creating", datasets: ["oficinas"] },
  { source: "files", state: "failed", datasets: ["ventas"] },
];

describe("a source's dashboard", () => {
  it("opens in the BI module's frame, on the table's dataset when one is given", () => {
    expect(sourceDashboard("sqlserver")).toBe("/bi/superset/dashboard/qd-src-sqlserver/");
    expect(sourceDashboard("sqlserver", "bi-superset")).toBe(
      "/apps/bi-superset/superset/dashboard/qd-src-sqlserver/",
    );
    const path = sourceDashboard("sqlserver", "bi-superset", "clientes");
    expect(
      path.startsWith("/apps/bi-superset/superset/dashboard/qd-src-sqlserver/?native_filters="),
    ).toBe(true);
    expect(decodeURIComponent(path.split("native_filters=")[1])).toContain(
      "NATIVE_FILTER-dataset:(extraFormData:(filters:!((col:dataset,op:IN,val:!('clientes')))",
    );
  });

  it("is offered for a table only once BI holds it and the person reads that dataset", () => {
    expect(boardFor(list, "sqlserver", "clientes")).toBe("sqlserver");
    expect(
      boardFor(list, "sqlserver", "otra"),
      "a dataset the person does not read",
    ).toBeUndefined();
    expect(boardFor(list, "agencias", "oficinas"), "still being made").toBeUndefined();
    expect(boardFor(list, "files", "ventas"), "failed").toBeUndefined();
    expect(boardFor(list, "nadie", "x"), "off: not in the list").toBeUndefined();
    expect(boardFor(undefined, "sqlserver", "clientes"), "list not read").toBeUndefined();
    expect(boardFor(list, undefined, "clientes"), "a dataset of no source").toBeUndefined();
  });

  it("is asked again while it is being made or removed", () => {
    expect(settling("creating")).toBe(true);
    expect(settling("removing")).toBe(true);
    expect(settling("ready")).toBe(false);
    expect(settling("off")).toBe(false);
  });

  it("says how many of a source's tables are checked", () => {
    expect(checkedShare({ chosen: [], datasets: ["a", "b"] })).toBe("none");
    expect(checkedShare({ chosen: ["a"], datasets: ["a", "b"] })).toBe("some");
    expect(checkedShare({ chosen: ["a", "b"], datasets: ["a", "b"] })).toBe("all");
    expect(checkedShare({ chosen: [], datasets: [] }), "nothing mapped").toBe("none");
    expect(checkedShare(undefined)).toBe("none");
  });

  it("asks before the last table checked is unchecked: the dashboard goes with it", () => {
    expect(lastChecked({ shown: true, others: 0 })).toBe(true);
    expect(lastChecked({ shown: true, others: 2 })).toBe(false);
    expect(lastChecked({ shown: false, others: 0 })).toBe(false);
  });
});
