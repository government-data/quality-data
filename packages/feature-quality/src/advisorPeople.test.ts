import { describe, expect, it } from "vitest";
import { dayPlus, found, problem, SHOWN } from "./advisorPeople";
import type { AdvisorPerson } from "./advisorsApi";

const person = (account: string, email: string, advisor?: string, delegated: string[] = []) =>
  ({
    account,
    email,
    advisor: advisor ?? null,
    source: advisor ? "email" : "none",
    offices: [],
    delegated,
  }) as AdvisorPerson;

const people = [
  person("a1", "ana@example.com", "5001"),
  person("a2", "bea@example.com", undefined, ["5002"]),
  person("a3", "cy@example.org"),
];

describe("the advisors page", () => {
  it("finds people by e-mail, code or delegated code, a page at most", () => {
    expect(found(people, "").map((p) => p.account)).toEqual(["a1", "a2", "a3"]);
    expect(found(people, "ANA").map((p) => p.account)).toEqual(["a1"]);
    expect(found(people, "5002").map((p) => p.account)).toEqual(["a2"]);
    expect(found(people, "5001").map((p) => p.account)).toEqual(["a1"]);
    const many = Array.from({ length: SHOWN + 5 }, (_, i) => person(`x${i}`, `x${i}@e.com`));
    expect(found(many, "x")).toHaveLength(SHOWN);
  });

  it("checks a delegation as the API does", () => {
    const codes = new Set(["5001", "5002"]);
    const ok = { advisor: "5001", delegate: "a3", until: "2026-12-20", reason: "vacaciones" };
    const today = "2026-12-07";
    expect(problem(ok, today, people, codes)).toBeUndefined();
    expect(problem({ ...ok, advisor: "9999" }, today, people, codes)).toBe("advisor");
    expect(problem({ ...ok, delegate: "a1" }, today, people, codes)).toBe("delegate");
    expect(problem({ ...ok, delegate: "" }, today, people, codes)).toBe("delegate");
    expect(problem({ ...ok, until: "2026-12-06" }, today, people, codes)).toBe("until");
    expect(problem({ ...ok, until: dayPlus(today, 367) }, today, people, codes)).toBe("until");
    expect(problem({ ...ok, reason: "  " }, today, people, codes)).toBe("reason");
  });

  it("adds days across a month and a year", () => {
    expect(dayPlus("2026-12-31", 1)).toBe("2027-01-01");
    expect(dayPlus("2026-12-07", 366)).toBe("2027-12-08");
  });
});
