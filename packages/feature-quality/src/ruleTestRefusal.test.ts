import { createRoot } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { QualityError, rulesApi, type Me } from "./api";
import { t } from "./i18n";
import en from "./locales/en.json";
import {
  createRuleTest,
  offersExtraction,
  RUN_PIPELINE,
  startRefusal,
  type TestRefusal,
} from "./ruleTest";

const REASONS: TestRefusal[] = [
  "lint",
  "columns",
  "mapping",
  "no_cut",
  "not_found",
  "forbidden",
  "gone",
  "other",
];

describe("why a test could not start", () => {
  it("names each refusal of the route by its code", () => {
    const cases: [number, unknown, TestRefusal][] = [
      [409, { error: "no_cut" }, "no_cut"],
      [422, { error: "lint", findings: [] }, "lint"],
      [422, { error: "columns" }, "columns"],
      [422, { error: "mapping" }, "mapping"],
      [404, { error: "not_found" }, "not_found"],
      [403, { error: "forbidden" }, "forbidden"],
    ];
    for (const [status, body, reason] of cases)
      expect(startRefusal(new QualityError(status, body))).toBe(reason);
  });

  it("keeps trying again for the network and the server only", () => {
    expect(startRefusal(new TypeError("Failed to fetch"))).toBe("other");
    expect(startRefusal(new QualityError(503, { error: "unavailable" }))).toBe("other");
    expect(startRefusal(new QualityError(500, undefined))).toBe("other");
    expect(startRefusal(new QualityError(409, { error: "something_else" }))).toBe("other");
  });

  it("says each reason in both languages, and never to try again for want of a cut", () => {
    for (const r of REASONS) {
      expect(t(`quality:editor.test.refused.${r}`)).not.toContain("editor.test.refused");
      expect(en.editor.test.refused[r]).toBeTruthy();
    }
    expect(t("quality:editor.test.refused.no_cut")).toBe(
      "Este dataset aún no tiene datos extraídos. Ejecutar una extracción para poder probar reglas.",
    );
    expect(en.editor.test.refused.no_cut).toBe(
      "This dataset has no extracted data yet. Run an extraction to test rules.",
    );
  });

  afterEach(() => vi.restoreAllMocks());

  it("shows a test refused for want of a cut as such", async () => {
    vi.spyOn(rulesApi, "test").mockRejectedValue(new QualityError(409, { error: "no_cut" }));
    const tester = createRoot(() =>
      createRuleTest(
        () => "loans",
        () => "refused.yaml",
      ),
    );
    await tester.run("yaml", "L-01");
    expect(tester.test()).toEqual({ phase: "refused", rule: "L-01", reason: "no_cut" });
  });

  it("names a test no longer there when asked after", async () => {
    vi.spyOn(rulesApi, "test").mockResolvedValue({ job: "j9", cut: "2026-12-01" });
    vi.spyOn(rulesApi, "readTest").mockRejectedValue(new QualityError(404, undefined));
    const tester = createRoot(() =>
      createRuleTest(
        () => "loans",
        () => "gone.yaml",
      ),
    );
    await tester.run("yaml");
    expect(tester.test()).toEqual({ phase: "refused", rule: undefined, reason: "gone" });
  });
});

describe("extracting a cut from a refused test", () => {
  const runner: Me = { is_admin: false, actions: [RUN_PIPELINE] };
  const reader: Me = { is_admin: false, actions: ["quality:ViewRules"] };
  const admin: Me = { is_admin: true, actions: [] };

  it("is offered with no cut yet to whoever may run the pipeline", () => {
    expect(offersExtraction("no_cut", runner)).toBe(true);
    expect(offersExtraction("no_cut", admin)).toBe(true);
  });

  it("is not offered without the right, before knowing who, or for another reason", () => {
    expect(offersExtraction("no_cut", reader)).toBe(false);
    expect(offersExtraction("no_cut", undefined)).toBe(false);
    for (const r of REASONS.filter((x) => x !== "no_cut"))
      expect(offersExtraction(r, runner)).toBe(false);
  });
});
