/**
 * A new table's form state (decision 0111, point 3): one row per column of
 * the proposal, what the person keeps of it, and the choices sent to
 * publish. Pure: the component holds it in a store.
 */
import type { Choices, ColumnOut, ProposalOut, ValidationOut } from "./api";
import { goingWith, unique, type AddableOut } from "./dimensions";

/** One column as the person leaves it. */
export interface ColumnState {
  column: string;
  field: string;
  /** Mapped (a field of the dataset) or left out. */
  mapped: boolean;
  description: string;
  roles: string[];
  /** The dimensions whose cell it keeps. */
  measures: string[];
  /** Validity's kind, when the person added validity with a kind. */
  kind: string | null;
  /** The validations kept, by id, with their severity. */
  validations: Record<string, string>;
  proposal: ColumnOut;
}

/** The whole form. */
export interface NewTableState {
  columns: ColumnState[];
  key: string[];
  negatives: string[];
  dashboard: boolean;
  accuracy: boolean;
  timeliness: boolean;
  ownersField: string | null;
  /** Where its layers go: `qd-lake` or a data bucket marked for layers. */
  bucket: string;
  /**
   * How its cuts load it (a files source's table, decision 0114): `snapshot`
   * (each cut its newest file), `replace` or `incremental` (every new file
   * added whole); none: the server's default.
   */
  load?: string;
}

/** A column as proposed: mapped, its checked roles, its cells and its validations. */
export function columnState(p: ColumnOut): ColumnState {
  return {
    column: p.column,
    field: p.field,
    mapped: true,
    description: "",
    roles: p.roles.filter((r) => r.checked).map((r) => r.role),
    measures: p.measures.map((m) => m.dimension),
    kind: null,
    validations: Object.fromEntries(p.validations.map((v) => [v.id, v.severity])),
    proposal: p,
  };
}

/**
 * The owners' field `field` as `p` offers it: none when the form offers no
 * owners' link (the directory registers no owner code's name, or the table
 * has no column so named) or `field` is not one of its choices, so a field
 * kept from before (a recovered draft) is never linked unseen.
 */
export const offeredOwners = (p: ProposalOut, field: string | null): string | null =>
  field !== null && p.owners?.candidates.includes(field) ? field : null;

/** The form for a proposal, all accepted. */
export function fromProposal(p: ProposalOut): NewTableState {
  return {
    columns: p.columns.map(columnState),
    key: p.columns.filter((c) => c.in_key).map((c) => c.column),
    negatives: p.columns.filter((c) => c.negatives).map((c) => c.column),
    dashboard: true,
    accuracy: true,
    timeliness: true,
    ownersField: p.owners?.proposed ?? null,
    bucket: bucketFor(p),
  };
}

/**
 * The form after a new proposal (the key or the negatives changed): each
 * column's defaults again, what the person wrote (mapped or not, the
 * description) and the table's switches kept, and the dimensions the
 * person removed or added kept removed or added.
 */
export function reproposed(was: NewTableState, p: ProposalOut): NewTableState {
  const before = new Map(was.columns.map((c) => [c.column, c]));
  return {
    ...was,
    ownersField: offeredOwners(p, was.ownersField),
    columns: p.columns.map((c) => {
      const fresh = columnState(c);
      const old = before.get(c.column);
      if (!old) return fresh;
      const proposed = old.proposal.measures.map((m) => m.dimension);
      let out: ColumnState = { ...fresh, mapped: old.mapped, description: old.description };
      for (const d of proposed.filter((d) => !old.measures.includes(d)))
        out = withoutDimension(out, d);
      for (const d of old.measures.filter((d) => !proposed.includes(d))) {
        const kind = d === "validity" ? old.kind : null;
        const a = c.addable.find(
          (x) => x.dimension === d && !x.unavailable && (!kind || x.kind === kind),
        );
        if (a) out = withDimension(out, a);
      }
      return out;
    }),
  };
}

const proposedDims = (c: ColumnState) => c.proposal.measures.map((m) => m.dimension);

/** The column's validations to show: the proposal's, and those its added dimensions bring. */
export function offered(c: ColumnState): ValidationOut[] {
  const proposed = proposedDims(c);
  const brought = c.proposal.addable
    .filter((a) => c.measures.includes(a.dimension) && !proposed.includes(a.dimension))
    .filter((a) => a.dimension !== "validity" || a.kind === c.kind)
    .flatMap((a) => a.validations);
  return unique([...c.proposal.validations, ...brought]);
}

/** `c` with dimension `a` on, and the validations it brings checked. */
export function withDimension(c: ColumnState, a: AddableOut): ColumnState {
  const proposed = proposedDims(c).includes(a.dimension);
  const brings = proposed
    ? c.proposal.validations.filter((v) => v.dimension === a.dimension)
    : a.validations;
  const validations = { ...c.validations };
  for (const v of brings) if (!(v.id in validations)) validations[v.id] = v.severity;
  return {
    ...c,
    measures: c.measures.includes(a.dimension) ? c.measures : [...c.measures, a.dimension],
    kind: a.dimension === "validity" ? (proposed ? null : (a.kind ?? null)) : c.kind,
    validations,
  };
}

/** `c` with `dimension` off, and the validations only it brought gone. */
export function withoutDimension(c: ColumnState, dimension: string): ColumnState {
  const measures = c.measures.filter((d) => d !== dimension);
  const going = goingWith(dimension, measures, offered(c), c.proposal.addable);
  const validations = Object.fromEntries(
    Object.entries(c.validations).filter(([id]) => !going.includes(id)),
  );
  return { ...c, measures, kind: dimension === "validity" ? null : c.kind, validations };
}

const toggled = (all: string[], one: string, on: boolean) =>
  on ? (all.includes(one) ? all : [...all, one]) : all.filter((x) => x !== one);

export { toggled };

/** What is sent to publish: the mapped columns and what each keeps. */
export function choices(s: NewTableState): Choices {
  const mapped = s.columns.filter((c) => c.mapped);
  const kept = new Set(mapped.map((c) => c.column));
  return {
    dashboard: s.dashboard,
    key: s.key.filter((k) => kept.has(k)),
    negatives: s.negatives.filter((n) => kept.has(n)),
    accuracy: s.accuracy,
    timeliness: s.timeliness,
    owners_field: s.ownersField,
    bucket: s.bucket,
    load: s.load ?? null,
    columns: mapped.map((c) => {
      const proposed = new Map(c.proposal.validations.map((v) => [v.id, v.severity]));
      const severities = Object.fromEntries(
        Object.entries(c.validations).filter(([id, sev]) => proposed.get(id) !== sev),
      );
      const description = c.description.trim();
      return {
        column: c.column,
        description: description === "" ? null : description,
        roles: c.roles,
        measures: c.measures,
        validity_kind: c.measures.includes("validity") ? c.kind : null,
        validations: Object.keys(c.validations),
        severities,
      };
    }),
  };
}

/** How many fields and validations the publish writes. */
export function counts(s: NewTableState): { fields: number; validations: number } {
  const mapped = s.columns.filter((c) => c.mapped);
  return {
    fields: mapped.length,
    validations: mapped.reduce((n, c) => n + Object.keys(c.validations).length, 0),
  };
}

/**
 * A kept draft put back into the form (`useDraft`): each column the
 * proposal still has takes the draft's choices with the proposal as it is
 * now (the draft keeps none); the table's switches and key as the draft
 * had them. A column the proposal no longer has is left out.
 */
export function restoredState(was: NewTableState, kept: Partial<NewTableState>): NewTableState {
  const keptColumns = new Map((kept.columns ?? []).map((c) => [c.column, c]));
  const list = (v: unknown, or: string[]) =>
    Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : or;
  const flag = (v: unknown, or: boolean) => (typeof v === "boolean" ? v : or);
  return {
    columns: was.columns.map((c) => {
      const k = keptColumns.get(c.column);
      return k ? { ...c, ...k, column: c.column, proposal: c.proposal } : c;
    }),
    key: list(kept.key, was.key),
    negatives: list(kept.negatives, was.negatives),
    dashboard: flag(kept.dashboard, was.dashboard),
    accuracy: flag(kept.accuracy, was.accuracy),
    timeliness: flag(kept.timeliness, was.timeliness),
    ownersField:
      typeof kept.ownersField === "string" || kept.ownersField === null
        ? kept.ownersField
        : was.ownersField,
    bucket: typeof kept.bucket === "string" ? kept.bucket : was.bucket,
    load: typeof kept.load === "string" ? kept.load : was.load,
  };
}

/**
 * The bucket the form holds for `p`: the fixed one (`bucket_only`: the
 * files source's data bucket, or where a dataset of that name lives),
 * else `wanted` when `p` offers it, else `qd-lake`.
 */
/**
 * The data bucket a files source reads, when the dataset must go there but
 * it is not marked for layers yet: the map cannot be published until an
 * administrator marks it (Settings → Lake, "Use for layers").
 */
export function bucketNotLayers(p: ProposalOut): string | undefined {
  return p.bucket_only && !p.buckets.includes(p.bucket_only) ? p.bucket_only : undefined;
}

export function bucketFor(p: ProposalOut, wanted?: string | null): string {
  if (p.bucket_only) return p.bucket_only;
  if (wanted && p.buckets.includes(wanted)) return wanted;
  return p.buckets[0] ?? "qd-lake";
}
