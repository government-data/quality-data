import { describe, expect, it } from "vitest";
import {
  byWhom,
  filesToConfirm,
  filesWithoutTables,
  inSomeSeries,
  patternTakes,
  type SavedLayout,
  hintsFor,
  landedName,
  mayConfirm,
  originOf,
  reread,
  shownSeparator,
  sizeOf,
  typeOf,
  validName,
  withEncoding,
  withSeparator,
  withType,
  acceptedText,
  rereadOn,
  sheetHints,
  sheetOf,
  type DelimitedFormat,
  type Layout,
} from "./filesApi";

/** A delimited layout's separator. */
const sep = (l: Layout) => (l.format as DelimitedFormat).separator;

const guess: Layout = {
  format: {
    format: "delimited",
    separator: { value: ";", origin: "detected", confidence: 98 },
    quote: { value: '"', origin: "detected", confidence: 90 },
  },
  encoding: { value: "windows1252", origin: "detected", confidence: 80 },
  header: { value: true, origin: "detected", confidence: 95 },
  columns: [
    {
      name: "Fecha",
      type: { value: { kind: "date", format: "dmy" }, origin: "detected", confidence: 99 },
    },
    { name: "Valor", type: { value: { kind: "integer" }, origin: "detected", confidence: 70 } },
  ],
};

describe("a layout edited by a person", () => {
  it("confirms only what changed", () => {
    const l = withType(guess, 1, { kind: "decimal", point: ",", grouping: ".", scale: 2 });
    expect(l.columns[1].type.origin).toBe("confirmed");
    expect(l.columns[0].type.origin).toBe("detected");
    expect(withEncoding(guess, "utf8").encoding).toMatchObject({
      value: "utf8",
      origin: "confirmed",
    });
  });

  it("reads a tab and an empty separator", () => {
    expect(sep(withSeparator(guess, "\\t")).value).toBe("\t");
    expect(sep(withSeparator(guess, "")).value).toBeNull();
    expect(shownSeparator("\t")).toBe("\\t");
    expect(shownSeparator(null)).toBe("");
  });

  it("keeps a type of the same kind, else starts a new one", () => {
    const d = { kind: "decimal", point: ".", grouping: null, scale: 4 } as const;
    expect(typeOf("decimal", d)).toBe(d);
    expect(typeOf("text", d)).toEqual({ kind: "text", max_chars: null });
    expect(typeOf("date", d)).toEqual({ kind: "date", format: "dd/MM/yyyy" });
  });

  it("says how an item came", () => {
    expect(originOf(guess.header)).toEqual({ origin: "detected", n: 95 });
    expect(originOf({ value: 1, origin: "confirmed", by: "a", at: "b" })).toEqual({
      origin: "confirmed",
    });
  });
});

describe("names and sizes", () => {
  it("takes Trino-safe names only", () => {
    expect(validName("movimientos_2")).toBe(true);
    expect(validName("2movs")).toBe(false);
    expect(validName("Movs")).toBe(false);
    expect(validName("")).toBe(false);
  });

  it("says sizes in KiB or MiB", () => {
    expect(sizeOf(10)).toBe("1 KiB");
    expect(sizeOf(3 << 20)).toBe("3.0 MiB");
  });
});

describe("who landed a file", () => {
  it("is a person's e-mail, a service account by its owner's, never an account's id", () => {
    expect(byWhom("ana@entidad.gov")).toEqual({ key: "byPerson", who: "ana@entidad.gov" });
    expect(byWhom("ana@entidad.gov", "0b8f…")).toEqual({
      key: "byServiceAccount",
      who: "ana@entidad.gov",
    });
    expect(byWhom(null, "0b8f…")).toEqual({ key: "byUnknown", who: "" });
    expect(byWhom(null, null, "listed")).toEqual({ key: "byListing", who: "" });
    expect(byWhom("a@x.test", null, "landed")).toEqual({ key: "byPerson", who: "a@x.test" });
  });
});

describe("the header switch and a file with no separator", () => {
  it("sends what the person set and keeps it confirmed when read again", () => {
    expect(hintsFor(guess, false)).toEqual({
      encoding: "windows1252",
      separator: ";",
      header: false,
    });
    const none = {
      ...guess,
      format: { ...(guess.format as DelimitedFormat), separator: { ...sep(guess), value: null } },
    };
    expect(hintsFor(none, true).separator).toBe("");
    const again: Layout = {
      ...guess,
      header: { value: false, origin: "detected", confidence: 100 },
      columns: [
        {
          name: "col_1",
          type: { value: { kind: "text", max_chars: null }, origin: "detected", confidence: 0 },
        },
        {
          name: "col_2",
          type: { value: { kind: "text", max_chars: null }, origin: "detected", confidence: 0 },
        },
      ],
    };
    const l = reread(guess, again);
    expect(l.columns.map((c) => c.name)).toEqual(["col_1", "col_2"]);
    expect(l.header).toMatchObject({ value: false, origin: "confirmed" });
    expect(l.encoding).toMatchObject({ value: "windows1252", origin: "confirmed" });
    expect(sep(l)).toMatchObject({ value: ";", origin: "confirmed" });
  });

  it("saves a file with no separator only once said to be one column", () => {
    expect(mayConfirm([], false)).toBe(true);
    expect(mayConfirm(["no_separator", "fixed_width"], false)).toBe(false);
    expect(mayConfirm(["no_separator"], true)).toBe(true);
  });

  it("names a landed file in NFC", () => {
    expect(landedName("Bogota\u0301 (1).csv")).toBe("Bogot\u00e1 (1).csv");
    expect(landedName("Bogota\u0301 (1).csv")).toHaveLength(14);
  });
});

describe("series of listed files", () => {
  it("takes a name by its series' pattern, folders included", () => {
    expect(
      patternTakes("serie/movimientos_{yyyy-mm-dd}.csv", "serie/movimientos_2026-12-01.csv"),
    ).toBe(true);
    expect(patternTakes("serie/movimientos_{yyyy-mm-dd}.csv", "movimientos_2026-12-01.csv")).toBe(
      false,
    );
    expect(patternTakes("a(1)*.csv", "a(1) x.csv")).toBe(true);
    expect(patternTakes(null, "anything")).toBe(true);
    const saved = [{ folder: "files", pattern: "serie/*.csv" }] as unknown as SavedLayout[];
    expect(inSomeSeries({ folder: "files", name: "serie/x.csv" }, saved)).toBe(true);
    expect(inSomeSeries({ folder: "files", name: "x.csv" }, saved)).toBe(false);
    expect(inSomeSeries({ folder: "otra", name: "serie/x.csv" }, saved)).toBe(false);
  });

  it("says a files source with a done listing and no table", () => {
    expect(filesWithoutTables("files", { state: "listed", tables: [] })).toBe(true);
    expect(filesWithoutTables("files", { state: "listing", tables: [] })).toBe(false);
    expect(filesWithoutTables("sqlserver", { state: "listed", tables: [] })).toBe(false);
  });
});

describe("files whose layout is to confirm", () => {
  it("lists the current files no layout reads, by folder and name", () => {
    const f = (folder: string, name: string, state = "current") => ({ folder, name, state });
    const files = [
      f("files", "serie/b.csv"),
      f("files", "a.csv"),
      f("files", "viejo.csv", "gone"),
      f("files", "serie/a.csv"),
    ];
    const none = filesToConfirm(files, []).map((x) => x.name);
    expect(none).toEqual(["a.csv", "serie/a.csv", "serie/b.csv"]);
    const saved = [{ folder: "files", pattern: "serie/*.csv" }] as unknown as SavedLayout[];
    expect(filesToConfirm(files, saved).map((x) => x.name)).toEqual(["a.csv"]);
  });
});

describe("a workbook's sheet", () => {
  const book: Layout = {
    format: {
      format: "sheet",
      sheet: { value: "clientes", origin: "detected", confidence: 100 },
      first_row: { value: 4, origin: "detected", confidence: 90 },
    },
    encoding: { value: "utf8", origin: "detected", confidence: 100 },
    header: { value: true, origin: "detected", confidence: 95 },
    columns: [],
  };

  it("sends its sheet, first row and header, never a separator", () => {
    expect(sheetOf(book)?.sheet.value).toBe("clientes");
    expect(sheetOf(guess)).toBeUndefined();
    expect(hintsFor(book, false)).toEqual({ sheet: "clientes", first_row: 4, header: false });
    expect(sheetHints("reporte")).toEqual({ sheet: "reporte" });
    expect(sheetHints("reporte", 2)).toEqual({ sheet: "reporte", first_row: 2 });
    expect(withSeparator(book, ";")).toBe(book);
  });

  it("confirms the sheet read again and the first row only when set", () => {
    const guessed = rereadOn(book, false);
    expect(sheetOf(guessed)?.sheet.origin).toBe("confirmed");
    expect(sheetOf(guessed)?.first_row.origin).toBe("detected");
    expect(sheetOf(rereadOn(book, true))?.first_row).toMatchObject({
      value: 4,
      origin: "confirmed",
    });
    const switched = reread(rereadOn(book, true), book);
    expect(switched.header.origin).toBe("confirmed");
    expect(sheetOf(switched)?.first_row.origin).toBe("confirmed");
  });

  it("lists the formats read", () => {
    expect(acceptedText(["csv", "xlsx"])).toBe("CSV, XLSX");
    expect(acceptedText(undefined)).toBe("CSV, TSV, TXT, XLSX, XLS, ODS");
  });
});
