import { describe, expect, it } from "vitest";
import {
  CUTS_IDLE_REFRESH_MS,
  CUTS_REFRESH_MS,
  cutsRefreshMs,
  cutsUnderWay,
  runFromAddress,
} from "./runDialogState";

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

  it("has none under way once every cut is done or failed", () => {
    expect(cutsUnderWay([{ state: "done" }, { state: "failed" }])).toBe(false);
    expect(cutsUnderWay([])).toBe(false);
    expect(cutsUnderWay(undefined)).toBe(false);
  });
});

describe("cutsRefreshMs", () => {
  it("reads soon while a cut is under way", () => {
    expect(cutsRefreshMs([{ state: "extracting" }], false)).toBe(CUTS_REFRESH_MS);
  });

  it("keeps reading, slower, while none is: one may start elsewhere", () => {
    expect(cutsRefreshMs([{ state: "done" }], false)).toBe(CUTS_IDLE_REFRESH_MS);
    expect(cutsRefreshMs([], false)).toBe(CUTS_IDLE_REFRESH_MS);
    expect(CUTS_IDLE_REFRESH_MS).toBeGreaterThan(CUTS_REFRESH_MS);
  });

  it("does not read while the page is hidden", () => {
    expect(cutsRefreshMs([{ state: "extracting" }], true)).toBeUndefined();
  });
});
