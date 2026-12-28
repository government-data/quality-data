/**
 * What the loads' page draws and checks (decision 0115), apart from the
 * page: a series' runs as a small chart with its band, a verdict's tone,
 * and the settings as a form edits them (the band's share as a percentage,
 * a table's override left empty when it inherits).
 */

import type { Tone } from "@knime-orchestador/feature-kit/ui";
import type { LoadRow, OverridesBody, RulesBody, SeriesView, SettingsBody } from "./loadsApi";

/** A verdict's tone: out of range warns, normal is good, the rest neutral. */
export function verdictTone(verdict: string): Tone {
  if (verdict === "anomaly" || verdict === "level_shift") return "warning";
  if (verdict === "normal") return "good";
  return "neutral";
}

/**
 * What a series' "zero rows is normal" says, as a text key's last part and
 * its value: `yes`/`no`, and why (`table`: its own value, `source`: the
 * source's, `newFiles`/`rows`: the default of its kind).
 */
export function zeroWhy(s: Pick<SeriesView, "zero_is_normal" | "zero_from" | "kind">): {
  value: "yes" | "no";
  why: "table" | "source" | "newFiles" | "rows";
} {
  const value = s.zero_is_normal ? "yes" : "no";
  if (s.zero_from === "table" || s.zero_from === "source") return { value, why: s.zero_from };
  return { value, why: s.kind === "new_files" ? "newFiles" : "rows" };
}

/** A point of the chart. */
export interface Dot {
  x: number;
  y: number;
  out: boolean;
  load: LoadRow;
}

/** A series' runs drawn in `w` × `h`: oldest left, rows up from 0. */
export interface Spark {
  /** The rows loaded, as an SVG path. */
  line: string;
  /** The band each load was judged against, as an SVG path of closed areas. */
  band: string;
  dots: Dot[];
  /** The rows at the chart's top. */
  top: number;
}

const PAD = 4;

/** The chart of `loads` (newest first, as the API gives them). */
export function spark(loads: LoadRow[], w: number, h: number): Spark {
  const runs = [...loads].reverse();
  const top = Math.max(1, ...runs.map((l) => Math.max(l.rows_loaded, l.expected_high ?? 0))) * 1.1;
  const x = (i: number) =>
    runs.length <= 1 ? w / 2 : PAD + (i * (w - 2 * PAD)) / (runs.length - 1);
  const y = (v: number) => h - PAD - (Math.max(0, v) / top) * (h - 2 * PAD);
  const r = (n: number) => Math.round(n * 10) / 10;
  const dots = runs.map((load, i) => ({
    x: r(x(i)),
    y: r(y(load.rows_loaded)),
    out: load.verdict === "anomaly" || load.verdict === "level_shift",
    load,
  }));
  const line = dots.map((d, i) => `${i === 0 ? "M" : "L"}${d.x} ${d.y}`).join(" ");
  // Each run of loads that had a band, as one area (a load still learning breaks it).
  const areas: string[] = [];
  let run: { x: number; lo: number; hi: number }[] = [];
  const close = () => {
    if (run.length === 1) {
      const p = run[0];
      run = [
        { ...p, x: p.x - 3 },
        { ...p, x: p.x + 3 },
      ];
    }
    if (run.length > 1) {
      const up = run.map((p, i) => `${i === 0 ? "M" : "L"}${p.x} ${p.hi}`).join(" ");
      const down = [...run]
        .reverse()
        .map((p) => `L${p.x} ${p.lo}`)
        .join(" ");
      areas.push(`${up} ${down} Z`);
    }
    run = [];
  };
  runs.forEach((l, i) => {
    if (l.expected_low == null || l.expected_high == null) return close();
    run.push({ x: r(x(i)), lo: r(y(l.expected_low)), hi: r(y(l.expected_high)) });
  });
  close();
  return { line, band: areas.join(" "), dots, top };
}

/** A number of rows in the person's language. */
export const rows = (n: number | null | undefined, locale: string) =>
  n == null ? "—" : Math.round(n).toLocaleString(locale);

/** A load's time, in seconds or minutes. */
export function took(ms: number | null | undefined): string {
  if (ms == null || ms < 0) return "—";
  if (ms < 60_000) return `${Math.max(1, Math.round(ms / 1000))} s`;
  return `${Math.round(ms / 60_000)} min`;
}

/** A three-way choice: as the source says, on, or off. */
export type Choice = "" | "on" | "off";

/** The rules as a form edits them. */
export interface RulesForm {
  enabled: boolean;
  sensitivity: string;
  weekly: boolean;
  warmup: string;
  /** The band's least width, in percent of the expected rows. */
  band: string;
  /** Empty: by each series (yes for a files set loaded only by new files). */
  zero: Choice;
}

/** A table's override as a form edits it: empty is "as the source". */
export interface OverrideForm {
  table: string;
  enabled: Choice;
  sensitivity: string;
  weekly: Choice;
  warmup: string;
  band: string;
  zero: Choice;
}

/** The settings as a form edits them. */
export interface SettingsForm {
  rules: RulesForm;
  mail: boolean;
  bell: boolean;
  /** Also watch a files load's rejected share, and every load's duration. */
  rejectedShare: boolean;
  duration: boolean;
  tables: OverrideForm[];
}

const pct = (share: number) => String(Math.round(share * 1000) / 10);
const choice = (b: boolean | null | undefined): Choice => (b == null ? "" : b ? "on" : "off");
const opt = (n: number | null | undefined, f: (n: number) => string = String) =>
  n == null ? "" : f(n);

/** The form of the API's settings. */
export function toForm(s: SettingsBody): SettingsForm {
  const r = s.rules;
  return {
    rules: {
      enabled: r.enabled,
      sensitivity: String(r.sensitivity),
      weekly: r.weekly_seasonality,
      warmup: String(r.warmup_runs),
      band: pct(r.min_relative_band),
      zero: choice(r.zero_is_normal),
    },
    mail: s.notify.mail,
    bell: s.notify.bell,
    rejectedShare: s.measures?.rejected_share ?? true,
    duration: s.measures?.duration ?? true,
    tables: Object.entries(s.tables ?? {}).map(([table, o]) => ({
      table,
      enabled: choice(o.enabled),
      sensitivity: opt(o.sensitivity),
      weekly: choice(o.weekly_seasonality),
      warmup: opt(o.warmup_runs),
      band: opt(o.min_relative_band, pct),
      zero: choice(o.zero_is_normal),
    })),
  };
}

/** An empty override for `table`. */
export const newOverride = (table: string): OverrideForm => ({
  table,
  enabled: "",
  sensitivity: "",
  weekly: "",
  warmup: "",
  band: "",
  zero: "",
});

/** What the form holds wrong, by field: `sensitivity`, `warmup`, `band`, `table`. */
export type FormError = { field: string; table?: string };

const num = (s: string) => (s.trim() === "" ? NaN : Number(s.trim().replace(",", ".")));
const okSensitivity = (s: string) => {
  const n = num(s);
  return Number.isFinite(n) && n >= 0.5 && n <= 50;
};
const okWarmup = (s: string) => {
  const n = num(s);
  return Number.isInteger(n) && n >= 1 && n <= 100;
};
const okBand = (s: string) => {
  const n = num(s);
  return Number.isFinite(n) && n >= 0 && n <= 100;
};

/** The form's mistakes; none when it may be saved. */
export function check(f: SettingsForm): FormError[] {
  const out: FormError[] = [];
  if (!okSensitivity(f.rules.sensitivity)) out.push({ field: "sensitivity" });
  if (!okWarmup(f.rules.warmup)) out.push({ field: "warmup" });
  if (!okBand(f.rules.band)) out.push({ field: "band" });
  const seen = new Set<string>();
  for (const o of f.tables) {
    const name = o.table.trim();
    if (!name || seen.has(name)) out.push({ field: "table", table: o.table });
    seen.add(name);
    if (o.sensitivity.trim() && !okSensitivity(o.sensitivity))
      out.push({ field: "sensitivity", table: o.table });
    if (o.warmup.trim() && !okWarmup(o.warmup)) out.push({ field: "warmup", table: o.table });
    if (o.band.trim() && !okBand(o.band)) out.push({ field: "band", table: o.table });
  }
  return out;
}

const fromChoice = (c: Choice) => (c === "" ? null : c === "on");
const fromOpt = (s: string, f: (n: number) => number = (n) => n) =>
  s.trim() === "" ? null : f(num(s));
const share = (n: number) => Math.round(n * 10) / 1000;

/** The API's settings of a form {@link check} passed; overrides that change nothing left out. */
export function fromForm(f: SettingsForm): SettingsBody {
  const rules: RulesBody = {
    enabled: f.rules.enabled,
    sensitivity: num(f.rules.sensitivity),
    weekly_seasonality: f.rules.weekly,
    warmup_runs: num(f.rules.warmup),
    min_relative_band: share(num(f.rules.band)),
    zero_is_normal: fromChoice(f.rules.zero),
  };
  const tables: Record<string, OverridesBody> = {};
  for (const o of f.tables) {
    const body: OverridesBody = {
      enabled: fromChoice(o.enabled),
      sensitivity: fromOpt(o.sensitivity),
      weekly_seasonality: fromChoice(o.weekly),
      warmup_runs: fromOpt(o.warmup),
      min_relative_band: fromOpt(o.band, share),
      zero_is_normal: fromChoice(o.zero),
    };
    if (Object.values(body).some((v) => v != null)) tables[o.table.trim()] = body;
  }
  return {
    rules,
    notify: { mail: f.mail, bell: f.bell },
    measures: { rejected_share: f.rejectedShare, duration: f.duration },
    tables,
  };
}
