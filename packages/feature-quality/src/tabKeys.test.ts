import { describe, expect, it } from "vitest";
import { tabFor } from "./tabKeys";

describe("tabFor", () => {
  it("moves with the arrows, wrapping at both ends", () => {
    expect(tabFor("ArrowRight", 0, 4)).toBe(1);
    expect(tabFor("ArrowRight", 3, 4)).toBe(0);
    expect(tabFor("ArrowLeft", 0, 4)).toBe(3);
  });
  it("goes to the first and last with Home and End, ignores other keys", () => {
    expect(tabFor("Home", 2, 4)).toBe(0);
    expect(tabFor("End", 0, 4)).toBe(3);
    expect(tabFor("Enter", 1, 4)).toBeUndefined();
  });
});
