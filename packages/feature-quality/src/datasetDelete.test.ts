import { describe, expect, it } from "vitest";
import { QualityError, type DeletionOut } from "./api";
import { deleteRefusal, mayDelete, removing, restorable } from "./datasetDelete";

const deletion = (mode: "keep" | "all", state: string): DeletionOut => ({
  dataset: "loans",
  mode,
  deleted_at: "2026-12-19T10:00:00Z",
  deleted_by: null,
  state,
  rules_files: [],
  fields: 0,
});

describe("deleting a mapped table (decision 0113)", () => {
  it("asks the name again only to delete it for good", () => {
    expect(mayDelete("keep", "loans", "")).toBe(true);
    expect(mayDelete("all", "loans", "loan")).toBe(false);
    expect(mayDelete("all", "loans", "loans")).toBe(true);
  });

  it("names who holds it in a refusal", () => {
    const err = new QualityError(409, { error: "referenced", names: ["clientes", "ledger"] });
    expect(deleteRefusal(err)).toEqual({
      key: "quality:delete.refused.referenced",
      names: "clientes, ledger",
    });
    expect(
      deleteRefusal(new QualityError(409, { error: "campaign_active", names: ["P"] })).key,
    ).toBe("quality:delete.refused.campaign_active");
    expect(deleteRefusal(new Error("x")).key).toBe("quality:delete.refused.other");
    expect(deleteRefusal(new QualityError(500, { error: "weird" })).key).toBe(
      "quality:delete.refused.other",
    );
  });

  it("is under way while gold is removed, restorable while kept", () => {
    expect(removing(deletion("all", "removing"))).toBe(true);
    expect(removing(deletion("all", "removed"))).toBe(false);
    expect(removing(deletion("keep", "kept"))).toBe(false);
    expect(restorable(deletion("keep", "kept"))).toBe(true);
    expect(restorable(deletion("keep", "restored"))).toBe(false);
    expect(restorable(deletion("all", "removing"))).toBe(false);
    expect(restorable(undefined)).toBe(false);
  });
});
