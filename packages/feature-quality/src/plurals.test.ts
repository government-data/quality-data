import { setLang } from "@knime-orchestador/i18n";
import { afterEach, describe, expect, it } from "vitest";
import { counted, t } from "./i18n";
import en from "./locales/en.json";
import es from "./locales/es.json";

type Tree = { [k: string]: string | Tree };

function texts(tree: Tree, at = ""): [string, string][] {
  return Object.entries(tree).flatMap(([k, v]) => {
    const path = at ? `${at}.${k}` : k;
    return typeof v === "string" ? [[path, v] as [string, string]] : texts(v, path);
  });
}

/** Nouns that change with the count, as a number before them writes them. */
const NOUNS = {
  es: /\{\{\s*\w+\s*\}\}\s+(registros|filas|archivos|carpetas|subcarpetas|columnas|campos|reglas|validaciones|días|horas|minutos|objetos|cuentas|envíos|formas|fallas|fallan|llaves|nuevos|cambiados|rechazadas|cargadas|cortes|tablas)\b/,
  en: /\{\{\s*\w+\s*\}\}\s+(records|rows|files|folders|sub-folders|columns|fields|rules|validations|days|hours|minutes|objects|accounts|sends|shapes|failures|keys|cuts|tables)\b/,
};

/** Texts whose count is never one: a fixed page size or depth, or "many" by name. */
const NEVER_ONE = new Set([
  "cuts.why.file_structure_changed_many",
  "editor.test.sampled",
  "files.bucket.skipped.depth",
]);

describe("counts in the quality texts", () => {
  afterEach(() => setLang("es"));

  it("give a count before a noun its singular and plural forms", () => {
    for (const [lang, tree] of Object.entries({ es, en }) as ["es" | "en", Tree][]) {
      const bare = texts(tree)
        .filter(([k, v]) => !/_(one|other)$/.test(k) && !NEVER_ONE.has(k) && NOUNS[lang].test(v))
        .map(([k]) => `${lang} ${k}`);
      expect(bare).toEqual([]);
    }
  });

  it("say one record and many records", () => {
    setLang("es");
    expect(t("quality:explorer.records", { n: "1", count: 1 })).toBe("1 registro");
    expect(t("quality:explorer.records", { n: "1.200", count: 1200 })).toBe("1.200 registros");
    expect(t("quality:explorer.records", { n: "0", count: 0 })).toBe("0 registros");
    setLang("en");
    expect(t("quality:explorer.records", { n: "1", count: 1 })).toBe("1 record");
    expect(t("quality:flow.cut.records", { n: "2", count: 2 })).toBe("2 records");
  });

  it("compose a text of several counts from their counted nouns", () => {
    setLang("es");
    expect(
      t("quality:mapForm.summary", {
        fields: counted("fields", 1),
        validations: counted("validations", 3),
      }),
    ).toBe("1 campo, 3 validaciones");
    expect(
      t("quality:sources.location.reached", {
        objects: counted("files", 1),
        folders: counted("folders", 2),
        more: "",
      }),
    ).toMatch(/^Conectó: 1 archivo y 2 carpetas justo/);
    expect(counted("ownersOf", 5, { n: "1", total: "5" })).toBe("1 de 5 (responsables)");
    setLang("en");
    expect(counted("rowsLoaded", 1)).toBe("1 row loaded");
    expect(counted("listedGone", 2)).toBe("2 gone");
  });
});
