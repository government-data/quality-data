import { describe, expect, it } from "vitest";
import { dateKey, encodingKey, shortYear, standardDate, standardEncoding } from "./standardNames";

describe("standard names", () => {
  it("reads earlier names as the standard ones", () => {
    expect(standardEncoding("windows1252")).toBe("windows-1252");
    expect(standardEncoding("latin1")).toBe("ISO-8859-1");
    expect(standardEncoding("UTF-8")).toBe("UTF-8");
    expect(standardEncoding("UTF-8-BOM")).toBe("UTF-8");
    expect(standardEncoding("utf8_bom")).toBe("UTF-8");
    expect(standardDate("dmy")).toBe("dd/MM/yyyy");
    expect(standardDate("ddMMyyyy")).toBe("ddMMyyyy");
  });

  it("keys the texts by either name", () => {
    expect(encodingKey("ISO-8859-1")).toBe("latin1");
    expect(encodingKey("latin1")).toBe("latin1");
    expect(dateKey("ddMMyy")).toBe("dmy_compact_short");
    expect(dateKey("compact")).toBe("compact");
  });

  it("knows the two-digit years", () => {
    expect(shortYear("dd/MM/yy")).toBe(true);
    expect(shortYear("yyMMdd")).toBe(true);
    expect(shortYear("ddMMyyyy")).toBe(false);
    expect(shortYear("dmy_short")).toBe(true);
  });
});
