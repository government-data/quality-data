/**
 * The map form's calls (decision 0111), the only place the form reaches
 * the API: a new table's proposal and its publish, a mapped dataset's form
 * and its change set, and the dashboard switch. The browser sends names,
 * never YAML.
 */
import { type components } from "@knime-orchestador/api-client";
import { api, csrf, done } from "../apiCore";

type S = components["schemas"];
export type ProposalOut = S["ProposalOut"];
export type ColumnOut = S["ColumnOut"];
export type ValidationOut = S["ValidationOut"];
export type CellOut = S["CellOut"];
export type Choices = S["Choices"];
export type ColumnChoice = S["ColumnChoice"];
export type PublishOut = S["PublishOut"];
export type MapFormOut = S["MapFormOut"];
export type FieldOut = S["FieldOut"];
export type RuleOut = S["RuleOut"];
export type UnmappedOut = S["UnmappedOut"];
export type ChangeIn = S["ChangeIn"];
export type SaveOut = S["SaveOut"];
export type KeyCheckAsked = S["KeyCheckAsked"];
export type KeyCheckOut = S["KeyCheckOut"];
export type KeyCounts = S["KeyCounts"];
export type DerivedBody = S["DerivedBody"];

const job = (id: string) => ({ params: { path: { job: id } } });
const dataset = (name: string) => ({ params: { path: { dataset: name } } });

export const mapFormApi = {
  /** The proposal for the map `id`'s sample, with the key and the amounts allowing negatives. */
  proposal: (id: string, key: string[] | null, negatives: string[]) =>
    done(
      api.POST("/quality/maps/{job}/proposal", {
        ...job(id),
        body: { key, negatives },
        headers: csrf(),
      }),
    ),
  /** Publishes the map `id` with the person's choices. */
  publish: (id: string, choices: Choices) =>
    done(api.POST("/quality/maps/{job}/publish", { ...job(id), body: choices, headers: csrf() })),
  /** A mapped dataset's form, as `main` has it. */
  read: (name: string) => done(api.GET("/quality/datasets/{dataset}/map-form", dataset(name))),
  /** Saves a change set made on the form read at `expected`. */
  save: (name: string, expected: string, changes: ChangeIn[]) =>
    done(
      api.POST("/quality/datasets/{dataset}/map-form", {
        ...dataset(name),
        body: { expected, changes },
        headers: csrf(),
      }),
    ),
  /** Queues how unique `key` (fields) is on the mapped dataset's newest cut. */
  checkDatasetKey: (name: string, key: string[]) =>
    done(
      api.POST("/quality/datasets/{dataset}/key-check", {
        ...dataset(name),
        body: { key },
        headers: csrf(),
      }),
    ),
  /** Queues how unique `key` (columns) is on the map `id`'s source table. */
  checkMapKey: (id: string, key: string[]) =>
    done(api.POST("/quality/maps/{job}/key-check", { ...job(id), body: { key }, headers: csrf() })),
  /** A key check's state and, once read, its counts. */
  readKeyCheck: (id: string) => done(api.GET("/quality/key-checks/{job}", job(id))),
  /** The dataset's derived fields on `main`, and the fields they may read. */
  derived: (name: string) => done(api.GET("/quality/datasets/{dataset}/derived", dataset(name))),
  /** Checks derived fields as a save would, without saving; a preview statement. */
  checkDerived: (name: string, body: DerivedBody) =>
    done(
      api.POST("/quality/datasets/{dataset}/derived/check", {
        ...dataset(name),
        body,
        headers: csrf(),
      }),
    ),
  /** Sets the dataset's derived fields, committed to `main`. */
  saveDerived: (name: string, body: DerivedBody) =>
    done(
      api.PUT("/quality/datasets/{dataset}/derived", { ...dataset(name), body, headers: csrf() }),
    ),
  /** Registers the dataset's own dashboard, or takes it out. */
  dashboard: (name: string, shown: boolean) =>
    done(
      api.PUT("/quality/datasets/{dataset}/dashboard", {
        ...dataset(name),
        body: { shown },
        headers: csrf(),
      }),
    ),
};
