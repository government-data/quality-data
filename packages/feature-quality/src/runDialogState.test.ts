import { describe, expect, it } from "vitest";
import { runFromAddress } from "./runDialogState";

describe("runFromAddress", () => {
  it("takes a dataset's name from a link", () => {
    expect(runFromAddress("clientes_naturales")).toBe("clientes_naturales");
    expect(runFromAddress(["asesores", "x"])).toBe("asesores");
  });

  it("refuses anything that is not a dataset's name", () => {
    expect(runFromAddress(undefined)).toBeUndefined();
    expect(runFromAddress("")).toBeUndefined();
    expect(runFromAddress("../x")).toBeUndefined();
    expect(runFromAddress("Clientes")).toBeUndefined();
    expect(runFromAddress("a".repeat(64))).toBeUndefined();
  });
});
