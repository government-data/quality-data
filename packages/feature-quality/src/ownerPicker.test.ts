import { describe, expect, it } from "vitest";
import { matching } from "./campaigns";

const all = [
  { code: "5001", group: "101", active: true },
  { code: "7002", group: "205", active: false },
  { code: "AB9", group: null, active: true },
];

describe("the owners a campaign's list shows", () => {
  it("are every one without a filter", () => expect(matching(all, " ")).toEqual(all));
  it("match the code or the group, any case", () => {
    expect(matching(all, "70").map((a) => a.code)).toEqual(["7002"]);
    expect(matching(all, "101").map((a) => a.code)).toEqual(["5001"]);
    expect(matching(all, "ab").map((a) => a.code)).toEqual(["AB9"]);
  });
});
