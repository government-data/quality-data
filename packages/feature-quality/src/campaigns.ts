/**
 * Campaigns as a form edits them (decision 0098, rulings 5 to 7): the
 * API's campaign turned into text fields and back, with the first
 * problem the form has, before the API checks again. Lists are typed one
 * per line or separated by commas. Pure.
 */

import { lang } from "@knime-orchestador/i18n";
import { type components } from "@knime-orchestador/api-client";

export type Campaign = components["schemas"]["Campaign"];
export type CampaignOut = components["schemas"]["CampaignOut"];
export type CampaignView = components["schemas"]["CampaignView"];
export type ApprovalOut = components["schemas"]["ApprovalOut"];

export const OWNER_KINDS = ["all", "group", "list"] as const;
export const GOAL_KINDS = ["close_percent", "score_at_least"] as const;
export const EVERY = ["weekly", "daily", "once"] as const;
export const DIMENSIONS = [
  "completeness",
  "consistency",
  "accuracy",
  "validity",
  "timeliness",
  "uniqueness",
] as const;
export const TIMEZONE = "America/Bogota";

export interface CampaignForm {
  name: string;
  /** Its name in English; empty: none (the name shows). */
  nameEn: string;
  datasets: string[];
  /** The dimensions of the rules it follows; none: every one (decision 0105). */
  dimensions: string[];
  ownerKind: (typeof OWNER_KINDS)[number];
  group: string;
  /** Owner codes, as typed. */
  owners: string;
  startsOn: string;
  endsOn: string;
  goalKind: (typeof GOAL_KINDS)[number];
  target: string;
  every: (typeof EVERY)[number];
  weeks: string;
  weekday: string;
  time: string;
  timezone: string;
  afterCut: boolean;
  reminder: boolean;
  reminderDays: string;
}

/** Why the form cannot be sent: the field at fault. */
export type Problem =
  "name" | "datasets" | "owners" | "dates" | "goal" | "weeks" | "time" | "reminder";

/** A new campaign: weekly on Monday at 08:00, nothing else on. */
export function emptyForm(): CampaignForm {
  return {
    name: "",
    nameEn: "",
    datasets: [],
    dimensions: [],
    ownerKind: "all",
    group: "",
    owners: "",
    startsOn: "",
    endsOn: "",
    goalKind: "close_percent",
    target: "",
    every: "weekly",
    weeks: "1",
    weekday: "1",
    time: "08:00",
    timezone: TIMEZONE,
    afterCut: false,
    reminder: false,
    reminderDays: "3",
  };
}

/** Items typed one per line or separated by commas, each once. */
export function listOf(text: string): string[] {
  const items = text
    .split(/[\n,]/)
    .map((s) => s.trim())
    .filter(Boolean);
  return [...new Set(items)];
}

/** The form of a stored campaign. */
export function formOf(c: Campaign): CampaignForm {
  const f = emptyForm();
  const s = c.schedule;
  return {
    ...f,
    name: c.name,
    nameEn: c.name_en ?? "",
    datasets: [...c.datasets],
    dimensions: [...(c.rules.dimensions ?? [])],
    ownerKind: c.owners.kind,
    group: c.owners.kind === "group" ? c.owners.group : "",
    owners: c.owners.kind === "list" ? c.owners.codes.join("\n") : "",
    startsOn: c.starts_on,
    endsOn: c.ends_on,
    goalKind: c.goal.kind,
    target: String(c.goal.target),
    every: s.every,
    weeks: String(s.weeks ?? 1),
    weekday: String(s.weekday ?? 1),
    time: s.time,
    timezone: s.timezone ?? TIMEZONE,
    afterCut: s.after_cut ?? false,
    reminder: s.reminder_days != null,
    reminderDays: String(s.reminder_days ?? f.reminderDays),
  };
}

const whole = (text: string, min: number, max: number): number | undefined => {
  const t = text.trim();
  if (!/^\d+$/.test(t)) return undefined;
  const n = Number(t);
  return n >= min && n <= max ? n : undefined;
};

/** Its datasets' rules not marked `campaign: false`, of the dimensions chosen (none: all). */
const rulesOf = (f: CampaignForm): Campaign["rules"] => ({
  kind: "marked",
  dimensions: f.dimensions,
});

function ownersOf(f: CampaignForm): Campaign["owners"] | undefined {
  if (f.ownerKind === "all") return { kind: "all" };
  if (f.ownerKind === "group") {
    return f.group.trim() ? { kind: "group", group: f.group.trim() } : undefined;
  }
  const codes = listOf(f.owners);
  return codes.length ? { kind: "list", codes } : undefined;
}

/** Days from `a` to `b` (`YYYY-MM-DD`). */
const span = (a: string, b: string) => (Date.parse(b) - Date.parse(a)) / 86_400_000;

/** The API's body for the form, or the first problem it has. */
export function bodyOf(f: CampaignForm): { body: Campaign } | { problem: Problem } {
  if (!f.name.trim()) return { problem: "name" };
  if (!f.datasets.length) return { problem: "datasets" };
  const rules = rulesOf(f);
  const owners = ownersOf(f);
  if (!owners) return { problem: "owners" };
  const days = span(f.startsOn, f.endsOn);
  if (!(days >= 0 && days <= 366)) return { problem: "dates" };
  const target = Number(f.target.trim().replace(",", "."));
  if (!f.target.trim() || !(target > 0 && target <= 100)) return { problem: "goal" };
  const weeks = whole(f.weeks, 1, 12);
  if (f.every === "weekly" && weeks === undefined) return { problem: "weeks" };
  if (!/^([01]\d|2[0-3]):[0-5]\d$/.test(f.time.trim())) return { problem: "time" };
  const reminder = f.reminder ? whole(f.reminderDays, 1, 60) : null;
  if (reminder === undefined || (reminder !== null && reminder >= days)) {
    return { problem: "reminder" };
  }
  return {
    body: {
      name: f.name.trim(),
      name_en: f.nameEn.trim() || null,
      datasets: f.datasets,
      rules,
      owners,
      starts_on: f.startsOn,
      ends_on: f.endsOn,
      goal: { kind: f.goalKind, target },
      schedule: {
        every: f.every,
        weeks: weeks ?? 1,
        weekday: Number(f.weekday),
        time: f.time.trim(),
        timezone: f.timezone.trim() || TIMEZONE,
        after_cut: f.afterCut,
        reminder_days: reminder,
      },
    },
  };
}

/** The refusal's code from the API's body, if it has one. */
export function refusalOf(body: unknown): string | undefined {
  const error = (body as { error?: unknown } | undefined)?.error;
  return typeof error === "string" ? error : undefined;
}

export type CampaignTab = "summary" | "scope" | "when" | "deliveries";

export interface DirectoryOwner {
  code: string;
  group?: string | null;
  active: boolean;
}

/** Those of `all` whose code or group holds `query` (any case). */
export function matching(all: DirectoryOwner[], query: string): DirectoryOwner[] {
  const q = query.trim().toLowerCase();
  if (!q) return all;
  return all.filter(
    (a) => a.code.toLowerCase().includes(q) || (a.group ?? "").toLowerCase().includes(q),
  );
}

/** A campaign's name as the person reads it: in English its English name, if it has one. */
export const nameOf = (c: Pick<Campaign, "name" | "name_en">, language = lang()) =>
  language.startsWith("en") && c.name_en ? c.name_en : c.name;
