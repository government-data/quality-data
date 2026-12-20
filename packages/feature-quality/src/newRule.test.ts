import { describe, expect, it } from "vitest";
import type { FindingOut, RuleView } from "./api";
import {
  emptyFile,
  fieldFile,
  freeId,
  GLOBAL_FILE,
  proposedAlert,
  withAlert,
  withNewRule,
  yamlText,
} from "./newRule";

describe("withNewRule", () => {
  it("adds the rule at the end of the rules list, before what follows it", () => {
    const yaml =
      "dataset: d\nrules:\n  - id: A-01\n    field: Amount\n    check: required\n\npopulations: {}\n";
    const out = withNewRule(yaml, "Email");
    expect(out.yaml).toBe(
      "dataset: d\nrules:\n  - id: A-01\n    field: Amount\n    check: required\n" +
        "  - id: Email-01\n    field: Email\n    check: required\n    campaign: auto\n\npopulations: {}\n",
    );
    expect(out.line).toBe(6);
    expect(out.yaml.split("\n")[out.line - 1]).toBe("  - id: Email-01");
  });

  it("keeps the list's indentation", () => {
    const out = withNewRule("rules:\n- id: A-01\n  field: Amount\n  check: required\n", "Email");
    expect(out.yaml).toBe(
      "rules:\n- id: A-01\n  field: Amount\n  check: required\n- id: Email-01\n  field: Email\n  check: required\n  campaign: auto\n",
    );
  });

  it("starts the list when the file has none, or an empty one", () => {
    expect(withNewRule("dataset: d\n", "Email").yaml).toBe(
      "dataset: d\nrules:\n  - id: Email-01\n    field: Email\n    check: required\n    campaign: auto\n",
    );
    expect(withNewRule("dataset: d\nrules: []\n", "Email").line).toBe(3);
  });
});

describe("freeId", () => {
  it("gives the field's next id no rule has", () => {
    expect(freeId('rules:\n  - id: "Email-01"\n  - id: Email-02 # x\n', "Email")).toBe("Email-03");
  });
});

describe("fieldFile", () => {
  it("is the field's name as a file, if it can be one", () => {
    expect(fieldFile("IDClientes_2")).toBe("IDClientes_2.yaml");
    expect(fieldFile("Código")).toBeUndefined();
    expect(fieldFile("a/b")).toBeUndefined();
  });

  it("starts empty, and a rule goes in its list", () => {
    expect(withNewRule(emptyFile("loans"), "Id").yaml).toBe(
      "dataset: loans\nrules:\n  - id: Id-01\n    field: Id\n    check: required\n    campaign: auto\n",
    );
  });
});

describe("emptyFile", () => {
  it("starts the table's global rules with no rules list", () => {
    const skeleton = emptyFile("loans", GLOBAL_FILE);
    expect(skeleton.startsWith("dataset: loans\n")).toBe(true);
    for (const section of ["lists", "derived", "measures", "references", "named"]) {
      expect(skeleton).toContain(`\n${section}: {}\n`);
    }
    expect(emptyFile("loans", "Id.yaml")).toBe("dataset: loans\nrules: []\n");
  });
});

describe("alerts", () => {
  it("writes the proposed alert into a new rule, plain when YAML reads it the same", () => {
    expect(withNewRule("dataset: d\nrules: []\n", "Area", "Campo vacío").yaml).toBe(
      "dataset: d\nrules:\n  - id: Area-01\n    field: Area\n    check: required\n" +
        "    campaign: auto\n    alert: Campo vacío\n",
    );
    expect(yamlText("Patrimonio ≠ activo − pasivo")).toBe("Patrimonio ≠ activo − pasivo");
    expect(yamlText("Nota: revisar")).toBe('"Nota: revisar"');
    expect(yamlText("yes")).toBe('"yes"');
    expect(yamlText("3 dígitos")).toBe('"3 dígitos"');
  });

  it("adds the alert at the end of a rule, or fills an empty one", () => {
    const yaml =
      "rules:\n  - id: A-01\n    field: A\n    check: required\n    campaign: auto\n\n" +
      '  - id: B-01\n    field: B\n    check: format\n    alert: ""\n    named: email\n';
    expect(withAlert(yaml, "A-01", "Campo vacío")).toBe(
      "rules:\n  - id: A-01\n    field: A\n    check: required\n    campaign: auto\n" +
        "    alert: Campo vacío\n\n" +
        '  - id: B-01\n    field: B\n    check: format\n    alert: ""\n    named: email\n',
    );
    expect(withAlert(yaml, "B-01", "Formato errado")).toContain(
      "    check: format\n    alert: Formato errado\n    named: email\n",
    );
    expect(withAlert(yaml, "C-01", "x")).toBeUndefined();
  });

  it("proposes the alert of the rule's check, for QR021 only", () => {
    const f = { code: "QR021", severity: "warning", rule: "R-01", message: "" } as FindingOut;
    const rules = [{ id: "R-01.Email", pattern: "format" }] as RuleView[];
    const alerts = { format: "Formato errado" };
    expect(proposedAlert(f, rules, alerts)).toEqual({ rule: "R-01", alert: "Formato errado" });
    expect(proposedAlert({ ...f, code: "QR020" }, rules, alerts)).toBeUndefined();
    expect(proposedAlert(f, rules, undefined)).toBeUndefined();
  });
});
