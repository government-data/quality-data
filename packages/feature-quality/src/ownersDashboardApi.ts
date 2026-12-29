/**
 * A table's link to the owners' dashboard (decision 0112, ruling 10): read
 * from its global rules, written there as a draft, approved at once by
 * whoever may approve rules.
 */
import { api, csrf, done } from "./apiCore";
import { draftsApi } from "./api";
import { type components } from "@knime-orchestador/api-client";

export type OwnersDashboard = components["schemas"]["OwnersDashboardOut"];

const at = (dataset: string) => ({ params: { path: { dataset } } });

/** What a change did: saved as a draft, and approved when the person may. */
export interface LinkSaved {
  draft: string;
  approved: boolean;
}

export const ownersDashboardApi = {
  read: (dataset: string) =>
    done(api.GET("/quality/datasets/{dataset}/owners-dashboard", at(dataset))),
  /** Links `field` to `directory`, or takes the link out (`null`). */
  async change(
    dataset: string,
    link: { directory: string; field: string; reference?: string | null } | null,
    approves: boolean,
  ): Promise<LinkSaved> {
    const saved = await done(
      api.PUT("/quality/datasets/{dataset}/owners-dashboard", {
        ...at(dataset),
        body: link,
        headers: csrf(),
      }),
    );
    if (!approves) return { draft: saved.id, approved: false };
    await draftsApi.approve(dataset, saved.id);
    return { draft: saved.id, approved: true };
  },
};

/** The share of records with a known owner, as shown: one decimal. */
export const percent = (p: number): string => `${(Math.round(p * 10) / 10).toString()} %`;

export type OwnerCodes = components["schemas"]["OwnerCodesOut"];

/**
 * The names an owner code's field goes by, registered on the owners'
 * directory (decision 0112, amendment of 2026-12-28): the map form proposes
 * the owners' link only for a column so named.
 */
export const ownerCodesApi = {
  read: () => done(api.GET("/quality/owners/code-fields")),
  save: (codeFields: string[]) =>
    done(
      api.PUT("/quality/owners/code-fields", {
        body: { code_fields: codeFields },
        headers: csrf(),
      }),
    ),
};

/** The names typed in one box, separated by commas, spaces or semicolons. */
export const codeNames = (text: string): string[] => {
  const out: string[] = [];
  for (const n of text.split(/[\s,;]+/)) {
    if (n && !out.some((o) => o.toLowerCase() === n.toLowerCase())) out.push(n);
  }
  return out;
};

/** A registered name: letters, digits and `_`, starting with a letter or `_`. */
export const validCodeName = (n: string): boolean => /^[A-Za-z_][A-Za-z0-9_]{0,127}$/.test(n);
