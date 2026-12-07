/**
 * The advisors' links and delegations, for administrators (decision 0098,
 * rulings 1 and 4, and the ruling of 2026-12-07): every person with their
 * link, link one by hand or back to the e-mail match, and delegate an
 * advisor's code to another person until a day, or revoke it.
 */

import { api, csrf, done } from "./apiCore";
import { type components } from "@knime-orchestador/api-client";

export type AdvisorPerson = components["schemas"]["AdvisorPerson"];
export type DirectoryEntry = components["schemas"]["AdvisorEntry"];
export type Delegation = components["schemas"]["Delegation"];

const person = (account: string) => ({ params: { path: { account } } });

export const advisorsApi = {
  people: () => done(api.GET("/quality/advisor-people")),
  /** An administrator's link: a code, or none. */
  link: (account: string, advisor: string | null) =>
    done(
      api.PUT("/quality/people/{account}/advisor", {
        ...person(account),
        body: { advisor },
        headers: csrf(),
      }),
    ),
  /** The administrator's link removed: linked by e-mail again. */
  unlink: (account: string) =>
    done(api.DELETE("/quality/people/{account}/advisor", { ...person(account), headers: csrf() })),
  delegations: () => done(api.GET("/quality/advisor-delegations")),
  delegate: (body: { advisor: string; delegate: string; until: string; reason: string }) =>
    done(api.POST("/quality/advisor-delegations", { body, headers: csrf() })),
  revoke: (id: string) =>
    done(
      api.POST("/quality/advisor-delegations/{id}/revoke", {
        params: { path: { id } },
        headers: csrf(),
      }),
    ),
};
