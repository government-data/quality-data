import { describe, expect, it } from "vitest";
import { blockOf, bodyOf, emptyRow, repeated, rowsOf, sameAs } from "./derivedForm";

const read = {
  fields: [{ name: "Interes", expr: "Saldo * Tasa / 100", type: "number", description: null }],
  mapped: [],
  functions: [],
};

describe("derived fields' form", () => {
  it("reads, sends and writes the block as the mapping does", () => {
    const rows = rowsOf(read);
    expect(bodyOf(rows)).toEqual({
      fields: { Interes: { expr: "Saldo * Tasa / 100", type: "number" } },
    });
    expect(blockOf(rows)).toBe(
      'derived:\n  "Interes": { expr: "Saldo * Tasa / 100", type: number }',
    );
    expect(sameAs(rows, read)).toBe(true);
    expect(sameAs([...rows, { ...emptyRow(), name: "X", expr: "1" }], read)).toBe(false);
    expect(blockOf([])).toBe("");
  });

  it("sorts by name, keeps a description and finds names written twice", () => {
    const a = { ...emptyRow(), name: "b", expr: "1", description: " d " };
    const b = { ...emptyRow(), name: "a ", expr: "2" };
    expect(blockOf([a, b]).split("\n")[1]).toContain('"a"');
    expect(blockOf([a])).toContain('description: "d"');
    expect([...repeated([a, b, { ...b }])]).toEqual(["a"]);
  });
});
