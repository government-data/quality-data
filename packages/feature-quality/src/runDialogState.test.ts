import { describe, expect, it } from "vitest";
import { cutsUnderWay, runFromAddress } from "./runDialogState";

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

describe("cutsUnderWay", () => {
  it("follows a list while a cut extracts, evaluates or waits", () => {
    expect(cutsUnderWay([{ state: "done" }, { state: "extracting" }])).toBe(true);
    expect(cutsUnderWay([{ state: "evaluating" }])).toBe(true);
    expect(cutsUnderWay([{ state: "waiting" }])).toBe(true);
    expect(cutsUnderWay([{ state: "extracting", wait: { reason: "waits_for_listing" } }])).toBe(
      true,
    );
  });

  it("stops once every cut is done or failed", () => {
    expect(cutsUnderWay([{ state: "done" }, { state: "failed" }])).toBe(false);
    expect(cutsUnderWay([])).toBe(false);
    expect(cutsUnderWay(undefined)).toBe(false);
  });
});
