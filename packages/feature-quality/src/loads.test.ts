import { describe, expect, it } from "vitest";
import { check, fromForm, newOverride, spark, toForm, took, verdictTone, zeroWhy } from "./loads";
import type { LoadRow, SettingsBody } from "./loadsApi";

const load = (n: number, verdict = "normal", band?: [number, number]): LoadRow => ({
  id: n,
  at: "2026-12-24T05:00:00Z",
  cut: "2026-12-24",
  dataset: "asesores",
  run: `r${n}`,
  rows_loaded: n,
  slot: "all",
  verdict,
  expected_low: band?.[0] ?? null,
  expected_high: band?.[1] ?? null,
});

const settings: SettingsBody = {
  rules: {
    enabled: true,
    sensitivity: 3,
    weekly_seasonality: false,
    warmup_runs: 5,
    min_relative_band: 0.1,
    zero_is_normal: false,
  },
  notify: { mail: true, bell: true },
  measures: { rejected_share: true, duration: false },
  tables: { "dbo.Asesores": { sensitivity: 4, zero_is_normal: true } },
};

describe("a series' chart", () => {
  it("draws the oldest load first and marks those out of range", () => {
    // Newest first, as the API gives them.
    const s = spark(
      [load(12, "anomaly", [900, 1040]), load(970, "normal", [900, 1040]), load(960, "learning")],
      100,
      40,
    );
    expect(s.dots.map((d) => d.load.rows_loaded)).toEqual([960, 970, 12]);
    expect(s.dots.map((d) => d.out)).toEqual([false, false, true]);
    expect(s.line.startsWith("M4 ")).toBe(true);
    expect(s.band).toMatch(/Z$/);
    expect(s.dots.every((d) => d.y >= 0 && d.y <= 40 && d.x >= 0 && d.x <= 100)).toBe(true);
  });

  it("has no band while the series learns, and one load sits in the middle", () => {
    const s = spark([load(5, "learning")], 100, 40);
    expect(s.band).toBe("");
    expect(s.dots[0].x).toBe(50);
  });

  it("keeps a zero load at the bottom", () => {
    const s = spark([load(0, "anomaly", [10, 20]), load(15, "normal", [10, 20])], 100, 40);
    expect(s.dots[1].y).toBe(36);
  });
});

describe("the settings' form", () => {
  it("gives back what it was given", () => {
    const f = toForm(settings);
    expect(f.rules.band).toBe("10");
    expect(f.tables[0]).toMatchObject({
      table: "dbo.Asesores",
      sensitivity: "4",
      zero: "on",
      enabled: "",
    });
    expect(check(f)).toEqual([]);
    expect(fromForm(f)).toEqual({
      ...settings,
      tables: {
        "dbo.Asesores": {
          enabled: null,
          sensitivity: 4,
          weekly_seasonality: null,
          warmup_runs: null,
          min_relative_band: null,
          zero_is_normal: true,
        },
      },
    });
  });

  it("refuses values out of range and repeated tables", () => {
    const f = toForm(settings);
    f.rules.sensitivity = "0.1";
    f.rules.warmup = "2.5";
    f.rules.band = "150";
    f.tables.push(newOverride("dbo.Asesores"));
    f.tables.push({ ...newOverride("x"), warmup: "0" });
    expect(check(f).map((e) => e.field)).toEqual([
      "sensitivity",
      "warmup",
      "band",
      "table",
      "warmup",
    ]);
  });

  it("keeps the source's zero unset as by each series", () => {
    const f = toForm({ ...settings, rules: { ...settings.rules, zero_is_normal: null } });
    expect(f.rules.zero).toBe("");
    expect(fromForm(f).rules.zero_is_normal).toBeNull();
    f.rules.zero = "off";
    expect(fromForm(f).rules.zero_is_normal).toBe(false);
  });

  it("leaves out an override that changes nothing and reads a comma", () => {
    const f = toForm({ ...settings, tables: {} });
    f.tables.push(newOverride("dbo.Nada"));
    f.rules.band = "12,5";
    const b = fromForm(f);
    expect(b.tables).toEqual({});
    expect(b.rules.min_relative_band).toBe(0.125);
  });
});

describe("small words", () => {
  it("tone and time", () => {
    expect(verdictTone("level_shift")).toBe("warning");
    expect(verdictTone("normal")).toBe("good");
    expect(verdictTone("learning")).toBe("neutral");
    expect(took(400)).toBe("1 s");
    expect(took(125_000)).toBe("2 min");
    expect(took(null)).toBe("—");
    expect(verdictTone("empty")).toBe("neutral");
  });

  it("why zero rows is normal or not", () => {
    expect(zeroWhy({ zero_is_normal: true, zero_from: "default", kind: "new_files" })).toEqual({
      value: "yes",
      why: "newFiles",
    });
    expect(zeroWhy({ zero_is_normal: false, zero_from: "default", kind: "rows" })).toEqual({
      value: "no",
      why: "rows",
    });
    expect(zeroWhy({ zero_is_normal: false, zero_from: "source", kind: "new_files" })).toEqual({
      value: "no",
      why: "source",
    });
    expect(zeroWhy({ zero_is_normal: true, zero_from: "table", kind: "rows" }).why).toBe("table");
  });
});
