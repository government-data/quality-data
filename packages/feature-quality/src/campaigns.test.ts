import { describe, expect, it } from "vitest";
import {
  bodyOf,
  emptyForm,
  formOf,
  listOf,
  nameOf,
  refusalOf,
  type CampaignForm,
} from "./campaigns";

const filled = (): CampaignForm => ({
  ...emptyForm(),
  name: " Diciembre ",
  datasets: ["clients"],
  dimensions: ["validity"],
  startsOn: "2026-12-01",
  endsOn: "2026-12-31",
  target: "50",
});

describe("campaign form", () => {
  it("starts weekly on Monday at 08:00 with nothing else on", () => {
    const f = emptyForm();
    expect([f.every, f.weeks, f.weekday, f.time, f.afterCut, f.reminder]).toEqual([
      "weekly",
      "1",
      "1",
      "08:00",
      false,
      false,
    ]);
  });

  it("reads lists by line or comma, each once", () => {
    expect(listOf(" a, b\nb\n\n c ")).toEqual(["a", "b", "c"]);
  });

  it("gives the API's body and reads it back", () => {
    const out = bodyOf(filled());
    expect("body" in out).toBe(true);
    if (!("body" in out)) return;
    expect(out.body.name).toBe("Diciembre");
    expect(out.body.rules).toEqual({ kind: "marked", dimensions: ["validity"] });
    expect(out.body.goal).toEqual({ kind: "close_percent", target: 50 });
    expect(out.body.schedule).toEqual({
      every: "weekly",
      weeks: 1,
      weekday: 1,
      time: "08:00",
      timezone: "America/Bogota",
      after_cut: false,
      reminder_days: null,
    });
    const back = formOf(out.body);
    expect(back.dimensions).toEqual(["validity"]);
    const all = bodyOf({ ...filled(), dimensions: [] });
    expect("body" in all && all.body.rules).toEqual({ kind: "marked", dimensions: [] });
    expect(bodyOf(back)).toEqual(out);
  });

  it("names the first field at fault", () => {
    const problem = (change: Partial<CampaignForm>) => {
      const out = bodyOf({ ...filled(), ...change });
      return "problem" in out ? out.problem : undefined;
    };
    expect(problem({ name: " " })).toBe("name");
    expect(problem({ datasets: [] })).toBe("datasets");
    expect(problem({ ownerKind: "group" })).toBe("owners");
    expect(problem({ endsOn: "2026-11-30" })).toBe("dates");
    expect(problem({ target: "0" })).toBe("goal");
    expect(problem({ target: "95,5" })).toBeUndefined();
    expect(problem({ weeks: "13" })).toBe("weeks");
    expect(problem({ time: "8:00" })).toBe("time");
    expect(problem({ reminder: true, reminderDays: "30" })).toBe("reminder");
    expect(problem({ reminder: true, reminderDays: "3" })).toBeUndefined();
  });

  it("reads the API's refusal code", () => {
    expect(refusalOf({ error: "name_taken" })).toBe("name_taken");
    expect(refusalOf(undefined)).toBeUndefined();
  });
});

describe("a campaign's name as read", () => {
  it("is its English name in English, if it has one; else its name", () => {
    const c = { name: "Campaña inicial", name_en: "Initial campaign" };
    expect(nameOf(c, "en")).toBe("Initial campaign");
    expect(nameOf(c, "es")).toBe("Campaña inicial");
    expect(nameOf({ name: "Campaña inicial", name_en: null }, "en")).toBe("Campaña inicial");
  });
  it("goes to the API trimmed, or none when empty", () => {
    const out = bodyOf({ ...filled(), nameEn: "  December " });
    expect("body" in out && out.body.name_en).toBe("December");
    const none = bodyOf(filled());
    expect("body" in none && none.body.name_en).toBeNull();
  });
});
