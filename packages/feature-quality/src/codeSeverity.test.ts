import { describe, expect, it } from "vitest";
import { withSeverity } from "./codeSeverity";

const CODE =
  "- id: MAP-Nit-required\n  field: Nit\n  check: required\n  severity: major\n  cause: capture";

describe("withSeverity", () => {
  it("writes the chosen severity on the rule's line", () => {
    expect(withSeverity(CODE, "blocking")).toContain("\n  severity: blocking\n");
  });
  it("leaves code without the line, or with no choice, as it is", () => {
    expect(withSeverity("- id: A\n  check: required", "minor")).toBe("- id: A\n  check: required");
    expect(withSeverity(CODE, undefined)).toBe(CODE);
  });
});
