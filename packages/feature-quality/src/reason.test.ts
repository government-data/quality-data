import { afterEach, describe, expect, it } from "vitest";
import { setLang } from "@knime-orchestador/i18n";
import { QualityError } from "./apiCore";
import { failureTextOf } from "./filesLocation";
import { failureReason } from "./mapStage";
import { refusal } from "./mapForm/refusal";
import {
  codeSentence,
  failedTo,
  failText,
  reasonText,
  refusedWith,
  whyOf,
  withSupport,
} from "./reason";
import "./i18n";

afterEach(() => setLang("es"));

describe("a failure's reason in words", () => {
  it("reads a refusal's code, words and request id", () => {
    const e = new QualityError(422, { error: "sheet_gone", message: "Hoja2" }, "18f4abc");
    expect(whyOf(e)).toEqual({
      code: "sheet_gone",
      status: 422,
      message: "Hoja2",
      requestId: "18f4abc",
    });
    expect(whyOf(new QualityError(500, { detail: ["a", "b"] })).message).toBe("a; b");
    expect(whyOf(new TypeError("Failed to fetch")).code).toBe("network");
    expect(whyOf(new Error("boom")).message).toBe("boom");
    expect(whyOf("x")).toEqual({});
  });

  it("says a known code as a sentence, from the shared reasons or the cuts' and files' own", () => {
    setLang("es");
    expect(codeSentence("table_not_listed")).toMatch(/^La tabla no estaba en el último listado/);
    expect(codeSentence("table_not_listed")).toMatch(/\.$/);
    // The cuts' reasons (lower case, no stop) read as a sentence too.
    expect(codeSentence("source_listing")).toMatch(/^La fuente se estaba listando.*\.$/);
    expect(codeSentence("separator")).toBe("El separador debe ser un solo carácter.");
    expect(codeSentence("never_heard_of")).toBeUndefined();
    expect(codeSentence("../x")).toBeUndefined();
  });

  it("never ends in a bare failure: the code, the status or that the cause is unknown", () => {
    setLang("es");
    expect(reasonText({ code: "never_heard_of" })).toBe(
      "El servidor lo rechazó con el código «never_heard_of».",
    );
    expect(reasonText({ status: 502 })).toBe("El servidor respondió 502.");
    expect(reasonText({})).toBe("No se sabe la causa; inténtalo de nuevo.");
    expect(reasonText({ message: "boom" })).toBe("El servidor dijo: «boom».");
  });

  it("adds the server's words and the request id", () => {
    setLang("es");
    const e = new QualityError(
      422,
      { error: "table_not_listed", message: "ventas.ventas" },
      "18f457fe",
    );
    expect(failText(e)).toBe(
      "La tabla no estaba en el último listado de la fuente (pudo estarse listando en ese momento): lista la fuente de nuevo y vuelve a mapear. " +
        "El servidor dijo: «ventas.ventas». Solicitud: 18f457fe.",
    );
    expect(failedTo("No se pudo mapear ventas.", new QualityError(503, undefined, "r1"))).toBe(
      "No se pudo mapear ventas. El servidor respondió 503. Solicitud: r1.",
    );
    expect(withSupport("Ya existe.", new QualityError(409, { error: "x" }))).toBe("Ya existe.");
  });

  it("speaks English too", () => {
    setLang("en");
    expect(failText(new QualityError(422, { error: "table_not_listed" }, "r2"))).toBe(
      "The table was not in the source's last listing (it may have been being listed at that moment): list the source again and map again. Request: r2.",
    );
    expect(reasonText({ code: "zz" })).toBe("The server refused it with code “zz”.");
  });

  it("uses a place's own text for its codes, else the reason", () => {
    setLang("es");
    const known = new QualityError(409, { error: "set_exists" }, "r3");
    expect(refusedWith("quality:flow.sets.refused", known)).toBe(
      "Ya hay un conjunto con ese nombre. Solicitud: r3.",
    );
    const other = new QualityError(422, { error: "lake_moving" });
    expect(refusedWith("quality:flow.sets.refused", other)).toMatch(/^El lago de la plataforma/);
  });
});

describe("a failed map", () => {
  it("says its job's reason and the engine's words", () => {
    setLang("es");
    expect(failureReason({ error: "table_not_listed" })).toMatch(/^La tabla no estaba/);
    expect(failureReason({ error: "statement_failed", detail: "Table 'x' does not exist" })).toBe(
      "Una consulta del motor falló. El servidor dijo: «Table 'x' does not exist».",
    );
    expect(failureReason({ error: "" })).toBe("No se sabe la causa; inténtalo de nuevo.");
  });

  it("in the map form, an unknown refusal says why after the generic text", () => {
    setLang("es");
    expect(refusal(new QualityError(500, { error: "catalog_unreachable" }, "r4"))).toBe(
      "No se pudo guardar. No se pudo leer el catálogo (Dolt) de la configuración; inténtalo de nuevo. Solicitud: r4.",
    );
    expect(refusal(new QualityError(409, { error: "bucket_fixed" }, "r5"))).toMatch(
      /Solicitud: r5\.$/,
    );
  });

  it("a location refusal keeps its own text, an unknown one says why", () => {
    setLang("es");
    expect(failureTextOf(new QualityError(403, { error: "location_denied" }, "r6"))).toMatch(
      /access key.*Solicitud: r6\.$/,
    );
    expect(failureTextOf(new QualityError(500, { error: "zz" }))).toBe(
      "No se pudo probar la ubicación. El servidor lo rechazó con el código «zz».",
    );
  });
});
