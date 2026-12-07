/**
 * The campaigns' calls (decision 0098, point 8): list, make, change and
 * delete a draft, what approving it would do, approve it, and one
 * campaign with its notifications.
 */

import { api, csrf, done } from "./apiCore";
import { type Campaign } from "./campaigns";

const path = (id: string) => ({ params: { path: { id } } });

export const campaignsApi = {
  list: () => done(api.GET("/quality/campaigns")),
  read: (id: string) => done(api.GET("/quality/campaigns/{id}", path(id))),
  create: (body: Campaign) => done(api.POST("/quality/campaigns", { body, headers: csrf() })),
  update: (id: string, body: Campaign) =>
    done(api.PUT("/quality/campaigns/{id}", { ...path(id), body, headers: csrf() })),
  remove: (id: string) =>
    done(api.DELETE("/quality/campaigns/{id}", { ...path(id), headers: csrf() })),
  approval: (id: string) => done(api.GET("/quality/campaigns/{id}/approval", path(id))),
  /** The advisors' directory to choose the advisors from: offices and codes, never e-mails. */
  directory: () => done(api.GET("/quality/campaign-advisors")),
  approve: (id: string) =>
    done(api.POST("/quality/campaigns/{id}/approve", { ...path(id), headers: csrf() })),
  /** An approved campaign withdrawn, with why: it notifies no more. */
  withdraw: (id: string, reason: string) =>
    done(
      api.POST("/quality/campaigns/{id}/withdraw", {
        ...path(id),
        body: { reason },
        headers: csrf(),
      }),
    ),
};
