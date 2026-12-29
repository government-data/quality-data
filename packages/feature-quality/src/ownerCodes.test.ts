import { describe, expect, it } from "vitest";
import { codeNames, validCodeName } from "./ownersDashboardApi";

describe("the owner code's registered names", () => {
  it("are read from one box, once each", () => {
    expect(codeNames(" CodAsesor, CodigoAsesor;codasesor  Cod_Resp ")).toEqual([
      "CodAsesor",
      "CodigoAsesor",
      "Cod_Resp",
    ]);
    expect(codeNames(" , ")).toEqual([]);
  });
  it("are names", () => {
    expect(validCodeName("CodAsesor")).toBe(true);
    expect(validCodeName("_x1")).toBe(true);
    expect(validCodeName("1x")).toBe(false);
    expect(validCodeName("cod-asesor")).toBe(false);
  });
});
