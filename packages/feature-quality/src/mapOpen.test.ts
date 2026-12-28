import { describe, expect, it } from "vitest";
import { findOpen, type OpenMap } from "./mapOpen";

const map = (over: Partial<OpenMap>): OpenMap => ({
  job: "j1",
  dataset: "asientos",
  table: "Finanzas.contab.Asientos",
  database: null,
  schema: "contab",
  name: "Asientos",
  stage: "sampled",
  error: null,
  since: "2026-12-19T10:00:00Z",
  manages: true,
  ...over,
});

describe("a table's open map", () => {
  it("is found by schema and name, case aside, in the source's own database", () => {
    const maps = [map({})];
    expect(findOpen(maps, undefined, "CONTAB", "asientos")?.job).toBe("j1");
    expect(findOpen(maps, undefined, "dbo", "Asientos")).toBeUndefined();
  });

  it("of another database is that database's only", () => {
    const maps = [map({ database: "Comercial", schema: "staging", name: "TiposRaros" })];
    expect(findOpen(maps, "comercial", "staging", "TiposRaros")).toBeDefined();
    expect(findOpen(maps, undefined, "staging", "TiposRaros")).toBeUndefined();
    expect(findOpen(maps, "Otra", "staging", "TiposRaros")).toBeUndefined();
  });

  it("named with no schema matches the table by its name", () => {
    const maps = [map({ schema: "", table: "Asientos" })];
    expect(findOpen(maps, undefined, "dbo", "Asientos")).toBeDefined();
  });
});
