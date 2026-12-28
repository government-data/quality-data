/**
 * The owners' links and delegations, for administrators (decision 0098,
 * rulings 1 and 4, and the ruling of 2026-12-07): every person with their
 * link, link one by hand or back to the e-mail match, and delegate an
 * owner's code to another person until a day, or revoke it.
 */

import { api, csrf, done } from "./apiCore";
import { type components } from "@knime-orchestador/api-client";

export type OwnerPerson = components["schemas"]["OwnerPerson"];
export type DirectoryEntry = components["schemas"]["OwnerEntry"];
export type Delegation = components["schemas"]["Delegation"];

const person = (account: string) => ({ params: { path: { account } } });

export const ownersApi = {
  people: () => done(api.GET("/quality/owner-people")),
  /** An administrator's link: a code, or none. */
  link: (account: string, owner: string | null) =>
    done(
      api.PUT("/quality/people/{account}/owner", {
        ...person(account),
        body: { owner },
        headers: csrf(),
      }),
    ),
  /** The administrator's link removed: linked by e-mail again. */
  unlink: (account: string) =>
    done(api.DELETE("/quality/people/{account}/owner", { ...person(account), headers: csrf() })),
  delegations: () => done(api.GET("/quality/owner-delegations")),
  delegate: (body: { owner: string; delegate: string; until: string; reason: string }) =>
    done(api.POST("/quality/owner-delegations", { body, headers: csrf() })),
  revoke: (id: string) =>
    done(
      api.POST("/quality/owner-delegations/{id}/revoke", {
        params: { path: { id } },
        headers: csrf(),
      }),
    ),
};
