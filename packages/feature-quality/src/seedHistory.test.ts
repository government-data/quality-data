import { describe, expect, it } from "vitest";
import { appliedCount, recordedBy, shortHash, stateKey, totalRows } from "./seedHistory";
import { type SeedStep } from "./seedApi";

const step = (id: string, state: string): SeedStep => ({
  step: id,
  state,
  hash: `sha256:${"ab".repeat(32)}`,
  release: "v0.1.0",
  rows: {},
  recorded_by: "a1",
  recorded_at: "2026-12-15T10:00:00Z",
});

describe("a source's seed", () => {
  it("counts a step's rows across its tables", () => {
    expect(totalRows({ "A.dbo.T": 20000, "A.dbo.U": 2000 })).toBe(22000);
    expect(totalRows({})).toBe(0);
  });

  it("shortens a hash to its first digits", () => {
    expect(shortHash(`sha256:${"0123456789ab".repeat(5)}abcd`)).toBe("0123456789ab");
  });

  it("counts the steps applied and names each state", () => {
    expect(appliedCount([step("0001-base", "applied"), step("0002-day-b", "undone")])).toBe(1);
    expect(stateKey("applied")).toBe("quality:seed.applied");
    expect(stateKey("undone")).toBe("quality:seed.undone");
  });
});

describe("recordedBy", () => {
  it("names the agent and its machine", () => {
    expect(recordedBy("updater/qd-master")).toEqual({
      key: "quality:seed.agent",
      machine: "qd-master",
    });
  });
  it("shortens an account's id as the drafts do", () => {
    expect(recordedBy("172e1820-cadb-4f7f-97b6-729797b6b02a")).toEqual({ name: "172e1820…" });
    expect(recordedBy("ana@example.org")).toEqual({ name: "ana@example.org" });
  });
});
