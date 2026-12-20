import { describe, expect, it } from "vitest";
import { percent } from "./ownersDashboardApi";

describe("the owners' dashboard link's share", () => {
  it("shows one decimal at most", () => {
    expect(percent(97.25)).toBe("97.3 %");
    expect(percent(100)).toBe("100 %");
    expect(percent(0)).toBe("0 %");
  });
});
