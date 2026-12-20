/**
 * The administrators' owners page, its pure part: people found by
 * e-mail or code, a delegation's form checked as the API checks it.
 */

import type { OwnerPerson } from "./ownersApi";

/** The most people shown at once. */
export const SHOWN = 50;
/** The longest reason the API takes. */
export const REASON_MAX = 500;
/** The longest a delegation lasts, in days from today. */
export const MAX_DAYS = 366;

/** The people whose e-mail, code or delegated codes hold `query`, at most {@link SHOWN}. */
export function found(people: OwnerPerson[], query: string): OwnerPerson[] {
  const q = query.trim().toLowerCase();
  const hit = (p: OwnerPerson) =>
    !q ||
    p.email.toLowerCase().includes(q) ||
    (p.owner ?? "").toLowerCase().includes(q) ||
    p.delegated.some((c) => c.toLowerCase().includes(q));
  return people.filter(hit).slice(0, SHOWN);
}

/** `YYYY-MM-DD` of `d` plus `days`, in UTC. */
export function dayPlus(d: string, days: number): string {
  const t = new Date(`${d}T00:00:00Z`);
  t.setUTCDate(t.getUTCDate() + days);
  return t.toISOString().slice(0, 10);
}

export interface DelegationForm {
  owner: string;
  delegate: string;
  until: string;
  reason: string;
}

/**
 * What is missing or wrong in `f` on `today` (`YYYY-MM-DD`): `owner`,
 * `delegate` (none, or the person linked to that code), `until` or
 * `reason`; none when it may be sent.
 */
export function problem(
  f: DelegationForm,
  today: string,
  people: OwnerPerson[],
  codes: Set<string>,
): string | undefined {
  if (!codes.has(f.owner.trim())) return "owner";
  const who = people.find((p) => p.account === f.delegate);
  if (!who || who.owner === f.owner.trim()) return "delegate";
  if (!f.until || f.until < today || f.until > dayPlus(today, MAX_DAYS)) return "until";
  const reason = f.reason.trim();
  if (!reason || reason.length > REASON_MAX) return "reason";
  return undefined;
}
