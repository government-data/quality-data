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
  untestable,
  type TestRefusal,
} from "./ruleTest";

const REASONS: TestRefusal[] = [
  "lint",
  "no_rules",
  "global",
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
      [422, { error: "no_rules", global: false }, "no_rules"],
      [422, { error: "no_rules", global: true }, "global"],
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

  it("sends the file's name and lists the errors of a refusal for lint", async () => {
    const finding = { code: "QR016", severity: "error", message: "m", line: 3 };
    const test = vi
      .spyOn(rulesApi, "test")
      .mockRejectedValue(new QualityError(422, { error: "lint", findings: [finding] }));
    const tester = createRoot(() =>
      createRuleTest(
        () => "loans",
        () => "Id.yaml",
      ),
    );
    await tester.run("yaml");
    expect(test).toHaveBeenCalledWith("loans", "yaml", undefined, [], "Id.yaml");
    expect(tester.test()).toEqual({
      phase: "refused",
      rule: undefined,
      reason: "lint",
      findings: [finding],
    });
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

describe("a file that cannot be tested", () => {
  it("is the global rules, or a file with no rule", () => {
    expect(untestable("reglas_globales.yaml", 0)).toBe("global");
    expect(untestable("reglas_globales.yaml", undefined)).toBe("global");
    expect(untestable("Id.yaml", 0)).toBe("no_rules");
    expect(untestable("Id.yaml", 2)).toBeUndefined();
    expect(untestable("Id.yaml", undefined)).toBeUndefined();
  });

  it("says why in both languages", () => {
    for (const why of ["global", "no_rules"] as const) {
      expect(t(`quality:editor.test.untestable.${why}`)).not.toContain("untestable");
      expect(en.editor.test.untestable[why]).toBeTruthy();
    }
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
