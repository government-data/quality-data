/**
 * A table's relations as its rules say them: its global rules' references
 * (with the fields the rules join to each) and the tables whose rules read
 * it.
 */
import { api, done } from "./apiCore";
import { type components } from "@knime-orchestador/api-client";

export type Relations = components["schemas"]["RelationsOut"];
export type RelationOut = components["schemas"]["RelationOut"];
export type ReaderOut = components["schemas"]["ReaderOut"];

export const relationsApi = {
  read: (dataset: string) =>
    done(api.GET("/quality/datasets/{dataset}/relations", { params: { path: { dataset } } })),
};

/** Whether there is anything to show: references, or tables reading it. */
export const hasRelations = (r: Relations | undefined): boolean =>
  !!r && (r.references.length > 0 || r.readers.length > 0 || r.hidden_readers > 0);

/** `dataset.field` for each field joined (`?` when none is derivable). */
export const sides = (dataset: string, fields: string[]): string =>
  fields.length ? fields.map((f) => `${dataset}.${f}`).join(", ") : `${dataset}.?`;
