import { describe, expect, it } from "vitest";
import type { SchemaNode } from "./explorer";
import { defaultName, mapRows, nameProblems } from "./mapTables";

const schemas: SchemaNode[] = [
  {
    name: "dbo",
    tables: [
      {
        schema: "dbo",
        name: "QdCargaFoto",
        columns: [{ name: "Id", data_type: "int" }],
        datasets: [],
        mark: "unread",
      },
      {
        schema: "dbo",
        name: "ClientesNaturales",
        columns: [],
        datasets: ["clientes_naturales"],
        mark: "read",
      },
      { schema: "dbo", name: "Viejo", columns: [], datasets: ["viejo"], mark: "gone" },
      {
        schema: "dbo",
        name: "SinListar",
        columns: [],
        datasets: ["sin"],
        mark: "read",
        unknown: true,
      },
    ],
  },
  {
    name: "stage",
    tables: [{ schema: "stage", name: "A", columns: [], datasets: [], mark: "unread" }],
  },
];

describe("map tables", () => {
  it("lists the listed tables, mapped ones with their datasets, by full name", () => {
    const rows = mapRows(schemas, "DMTransaccional");
    expect(rows.map((r) => r.ref)).toEqual([
      "DMTransaccional.dbo.ClientesNaturales",
      "DMTransaccional.dbo.QdCargaFoto",
      "DMTransaccional.stage.A",
    ]);
    expect(rows[0].datasets).toEqual(["clientes_naturales"]);
    expect(rows[1].columns).toBe(1);
  });

  it("keeps one schema, and what the filter asks for", () => {
    expect(mapRows(schemas, undefined, "DBO").map((r) => r.ref)).toEqual([
      "dbo.ClientesNaturales",
      "dbo.QdCargaFoto",
    ]);
    expect(mapRows(schemas, undefined, undefined, "carga").map((r) => r.name)).toEqual([
      "QdCargaFoto",
    ]);
  });

  it("names a dataset as its table", () => {
    expect(defaultName(mapRows(schemas, undefined, "dbo")[1])).toBe("qd_carga_foto");
  });

  it("refuses an invalid, taken or repeated name", () => {
    const p = nameProblems(
      [
        { ref: "a", dataset: "Mal" },
        { ref: "b", dataset: "clientes" },
        { ref: "c", dataset: "x" },
        { ref: "d", dataset: "x" },
        { ref: "e", dataset: "bien" },
      ],
      [{ name: "clientes" }],
    );
    expect(Object.fromEntries(p)).toEqual({ a: "invalid", b: "taken", c: "twice", d: "twice" });
  });
});
