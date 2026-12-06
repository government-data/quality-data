/**
 * Who is signed in: the core's session, on the same site (core decision
 * 0107). The module's web runs in the core's frame under `/quality/`; the
 * person signed in at the core, whose `/api/auth/me` answers who they are.
 * The module never signs anyone in or out itself.
 */
import { ApiError, createFeatureKeys } from "@knime-orchestador/query";
import type { Session } from "@knime-orchestador/feature-kit";

/** The signed-in person, as the core's `/api/auth/me` answers. */
export type Me = Session & { email: string; version: string };

/** The auth query-key namespace. */
export const authKeys = createFeatureKeys("auth");

/** The key the current-session query lives under. */
export const meKey = () => authKeys.detail("me");

/** The signed-in person, or a thrown `ApiError` (401: no session). */
export async function getMe(): Promise<Me> {
  const r = await fetch("/api/auth/me", { credentials: "same-origin" });
  if (!r.ok) throw new ApiError(r.status, `session ${r.status}`);
  return (await r.json()) as Me;
}
