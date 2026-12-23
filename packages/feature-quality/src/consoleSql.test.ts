import { afterEach, describe, expect, it } from "vitest";
import {
  catalogOf,
  firstStatement,
  formatted,
  schemaQuery,
  setCatalogs,
  setEngine,
  tableQuery,
} from "./consoleSql";

const CATALOGS = [
  { bucket: "qd-lake", catalog: "lake_qd_lake", schemas: ["quality_gold", "loans_bronze"] },
  { bucket: "datos-a", catalog: "lake_datos_a", schemas: ["quality_gold", "o'brien_bronze"] },
];

afterEach(() => {
  setEngine(undefined);
  setCatalogs([]);
});

describe("the console's statements", () => {
  it("are laid out as Trino reads them", () => {
    setEngine("trino");
    expect(formatted("select a,b from lake_qd_lake.x.y where a=1 limit 5")).toBe(
      "SELECT\n  a,\n  b\nFROM\n  lake_qd_lake.x.y\nWHERE\n  a = 1\nLIMIT\n  5",
    );
  });

  it("propose a lake table's records through its bucket's catalog, its names quoted", () => {
    setEngine("trino");
    setCatalogs(CATALOGS);
    expect(tableQuery("loans_bronze", 'we"ird')).toBe(
      'SELECT\n  *\nFROM\n  "lake_qd_lake"."loans_bronze"."we""ird"\nLIMIT\n  100',
    );
    expect(tableQuery("quality_gold", "v_findings", "datos-a")).toContain(
      '"lake_datos_a"."quality_gold"."v_findings"',
    );
  });

  it("find a namespace's catalog by its bucket, then by who lists it, then the first", () => {
    setCatalogs(CATALOGS);
    expect(catalogOf("o'brien_bronze")).toBe("lake_datos_a");
    expect(catalogOf("quality_gold", "datos-a")).toBe("lake_datos_a");
    expect(catalogOf("unknown_silver")).toBe("lake_qd_lake");
    setCatalogs([]);
    expect(catalogOf("loans_bronze")).toBeUndefined();
  });

  it("list every bucket's tables first, and a namespace's from its catalog, its name quoted", () => {
    setEngine("trino");
    setCatalogs(CATALOGS);
    const q = schemaQuery("o'brien_bronze");
    expect(q).toContain('"lake_datos_a".information_schema.tables');
    expect(q).toContain("table_schema = 'o''brien_bronze'");
    const first = firstStatement() ?? "";
    expect(first).toContain('"lake_qd_lake".information_schema.tables');
    expect(first).toContain('"lake_datos_a".information_schema.tables');
    expect(first).toContain("UNION ALL");
    expect(first).not.toMatch(/\blake\.information_schema/);
  });

  it("format nothing and propose no listing for an engine they do not know", () => {
    setCatalogs(CATALOGS);
    for (const e of [undefined, "other", "constructor"]) {
      setEngine(e);
      expect(formatted("select 1")).toBeUndefined();
      expect(schemaQuery("x")).toBeUndefined();
      expect(firstStatement()).toBeUndefined();
      expect(tableQuery("a", "b")).toBe('SELECT * FROM "lake_qd_lake"."a"."b" LIMIT 100');
    }
  });
});
