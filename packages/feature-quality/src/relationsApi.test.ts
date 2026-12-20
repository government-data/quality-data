import { describe, expect, it } from "vitest";
import { hasRelations, sides, type Relations } from "./relationsApi";

const none: Relations = { references: [], readers: [], hidden_readers: 0 };

describe("relations", () => {
  it("are shown only when there is a reference, a reader or an unseen one", () => {
    expect(hasRelations(undefined)).toBe(false);
    expect(hasRelations(none)).toBe(false);
    expect(hasRelations({ ...none, hidden_readers: 1 })).toBe(true);
    expect(
      hasRelations({
        ...none,
        readers: [{ dataset: "a", reference: "b", key: "K", where: null, fields: [] }],
      }),
    ).toBe(true);
  });
  it("name each joined field, or a mark when none is derivable", () => {
    expect(sides("clientes", ["CodAsesor"])).toBe("clientes.CodAsesor");
    expect(sides("clientes", ["A", "B"])).toBe("clientes.A, clientes.B");
    expect(sides("clientes", [])).toBe("clientes.?");
  });
});
