import { describe, expect, it } from "vitest";
import { waitCode, waitWhen, waitWords } from "./cutWait";

describe("a cut's wait", () => {
  it("says the bell's words", () => {
    expect(waitWords({ reason: "waits_for_reference", subject: "asesores" })).toBe(
      "Esperando el corte de hoy de asesores",
    );
    expect(waitWords({ reason: "waits_for_file", subject: null })).toBe(
      "Esperando un archivo nuevo",
    );
    expect(waitWords({ reason: "waits_for_listing", subject: "src_sqlserver__db" })).toBe(
      "Esperando el listado de la fuente",
    );
  });
  it("reads a refusal's class as its wait", () => {
    expect(waitCode("reference_cut_running")).toBe("waits_for_reference");
    expect(waitCode("source_listing")).toBe("waits_for_listing");
    expect(waitCode("gold_not_installed")).toBe("waits_for_gold");
    expect(waitCode("something_new")).toBe("waits_for_reference");
  });
  it("says until when, when known", () => {
    const at = (s: string) => s.slice(11, 16);
    const w = { reason: "waits_for_reference", subject: "a", since: "2026-12-27T18:00:00Z" };
    expect(waitWhen({ ...w, until: "2026-12-28T00:00:00Z" }, at)).toBe(
      "Desde 18:00; espera hasta 00:00, luego el corte sigue igual.",
    );
    expect(waitWhen({ ...w, until: null }, at)).toBe("Desde 18:00.");
  });
});
