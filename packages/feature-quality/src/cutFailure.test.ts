import { describe, expect, it } from "vitest";
import { failureText, failureWords, fileFailure, heldFiles, splitReason } from "./cutFailure";

describe("a files cut's failure", () => {
  it("reads the file, the code and the columns a convert step names", () => {
    expect(fileFailure("file ventas_2026.csv: source_column_gone: Saldo, Valor")).toEqual({
      file: "ventas_2026.csv",
      code: "source_column_gone",
      item: undefined,
      columns: ["Saldo", "Valor"],
    });
    expect(fileFailure("file a.csv: layout_mismatch (separator)")).toMatchObject({
      file: "a.csv",
      code: "layout_mismatch",
      item: "separator",
      columns: [],
    });
    expect(fileFailure("Table 'x' does not exist")).toBeUndefined();
    expect(fileFailure(null)).toBeUndefined();
  });

  it("says a cut stopped by a changed file: the file, its change and what to do", () => {
    const cut = {
      failed_at: "extract",
      error: "file_structure_changed",
      detail: "file ventas/v3.csv: source_column_gone: valor",
    };
    const w = failureWords(cut);
    expect(w.detail).toBeUndefined();
    expect(w.why?.key).toBe("quality:cuts.why.file_structure_changed");
    const text = failureText(cut, w);
    expect(text).toContain("ventas/v3.csv");
    expect(text).toContain("valor");
    expect(text).not.toContain("source_column_gone");
  });

  it("names every file a cut stopped on, each with its change", () => {
    const cut = {
      error: "file_structure_changed",
      detail: "file a.csv: file_new_columns: valor, canal; file b.csv: file_new_columns: canal",
    };
    expect(heldFiles(cut.detail)?.map((h) => [h.file, h.columns])).toEqual([
      ["a.csv", ["valor", "canal"]],
      ["b.csv", ["canal"]],
    ]);
    const w = failureWords(cut);
    expect(w.why?.key).toBe("quality:cuts.why.file_structure_changed_many");
    const text = failureText(cut, w);
    expect(text).toContain("a.csv");
    expect(text).toContain("b.csv");
    expect(text).not.toContain("file_new_columns");
  });

  it("says a column gone from a file in the files' words, naming both, with no raw line", () => {
    const cut = {
      failed_at: "convert",
      error: "source_column_gone",
      detail: "file ventas.csv: source_column_gone: Saldo",
    };
    const w = failureWords(cut);
    expect(w.detail).toBeUndefined();
    const text = failureText(cut, w);
    expect(text).toContain("ventas.csv");
    expect(text).toContain("Saldo");
    expect(text).not.toContain("listar la fuente de nuevo");
  });
});

describe("a database cut's failure", () => {
  it("keeps a database cut's reason and the engine's words", () => {
    const cut = {
      failed_at: "extract",
      error: "source_column_gone",
      detail: "Column 'saldo' cannot be resolved",
    };
    const w = failureWords(cut);
    expect(w.detail).toBe("Column 'saldo' cannot be resolved");
    expect(failureText(cut, w)).toContain("listar la fuente de nuevo");
  });

  it("says a lake table its machine's clock broke, naming it, with the engine's words", () => {
    const cut = {
      failed_at: "evaluate",
      error: "statement_failed",
      detail: "Error processing metadata for table quality_gold.run_summary",
    };
    const w = failureWords(cut);
    expect(w.why?.key).toBe("quality:cuts.why.table_metadata_broken");
    expect(w.why?.values.table).toBe("quality_gold.run_summary");
    expect(w.detail).toBe(cut.detail);
    expect(failureText(cut, w)).toContain("quality_gold.run_summary");
    expect(failureText(cut, w)).toContain("reloj");
  });

  it("says a write the lake refused for a clock behind", () => {
    const cut = {
      failed_at: "evaluate",
      error: "statement_failed",
      detail:
        "Invalid update timestamp 1798162818591: before last snapshot log entry at 1798162888566",
    };
    const w = failureWords(cut);
    expect(w.why?.key).toBe("quality:cuts.why.lake_clock_behind");
    expect(w.detail).toBe(cut.detail);
    expect(failureText(cut, w)).toContain("reloj");
  });

  it("falls back to the cut's reason for a files code with no words of its own", () => {
    const cut = {
      failed_at: "convert",
      error: "file_unreadable",
      detail: "file a.csv: file_unreadable",
    };
    expect(failureText(cut, failureWords(cut))).toBe(
      failureText({ error: "file_unreadable" }, failureWords({ error: "file_unreadable" })),
    );
  });
});

describe("a cut refused for a referenced dataset", () => {
  it("names the dataset whose cut of the day was not ready", () => {
    const w = failureWords({
      failed_at: "evaluate",
      error: "reference_cut_missing",
      reference: "detallado_operaciones",
    });
    expect(w.why).toEqual({
      key: "quality:cuts.why.reference_cut_missing_of",
      values: { dataset: "detallado_operaciones" },
    });
    expect(w.detail).toBeUndefined();
  });

  it("keeps the general words when the dataset is not known", () => {
    const w = failureWords({ failed_at: "evaluate", error: "reference_cut_missing" });
    expect(w.why?.key).toBe("quality:cuts.why.reference_cut_missing");
  });
});

describe("a reason cut in cause and what to do", () => {
  it("cuts at the first «; »", () => {
    expect(splitReason("la fuente se estaba listando; correrlo de nuevo")).toEqual({
      cause: "la fuente se estaba listando",
      todo: "Correrlo de nuevo",
    });
  });

  it("cuts at a sentence's end when there is no «; »", () => {
    expect(splitReason("el lago rechazó la escritura. Revisar los relojes")).toEqual({
      cause: "el lago rechazó la escritura",
      todo: "Revisar los relojes",
    });
  });

  it("keeps a reason with neither whole", () => {
    expect(splitReason("el mapeo no dice de qué tabla leer")).toEqual({
      cause: "el mapeo no dice de qué tabla leer",
    });
    expect(splitReason("")).toEqual({ cause: "" });
  });

  it("says a derive's missing column apart from a dropped source column", () => {
    const w = failureWords({
      failed_at: "derive",
      error: "column_not_found",
      detail: "Insert column name does not exist in target table: x",
    });
    expect(w.why?.key).toBe("quality:cuts.why.derive_column_missing");
    expect(w.detail).toContain("target table");
  });
});
