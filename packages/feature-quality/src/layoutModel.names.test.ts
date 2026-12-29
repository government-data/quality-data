import { describe, expect, it } from "vitest";
import { newStep, reducedYear, tokenOf } from "./layoutModel";

describe("name patterns and pad_left", () => {
  it("tells a reduced year from a whole one", () => {
    expect(tokenOf("EP205{yMMdd}")).toBe("yMMdd");
    expect(reducedYear("EP205{yMMdd}")).toBe(true);
    expect(reducedYear("x_{yyMMdd}.txt")).toBe(true);
    expect(reducedYear("x_{yyyyMMdd}.txt")).toBe(false);
    expect(reducedYear("x_{yyyymmdd}.txt")).toBe(false);
    expect(reducedYear("plain.txt")).toBe(false);
  });
  it("starts pad_left as a zfill of two", () => {
    expect(newStep("pad_left")).toEqual({ pad_left: { width: 2, char: "0" } });
  });
});
