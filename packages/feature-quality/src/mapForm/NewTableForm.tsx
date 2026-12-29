import { createSignal, For, onMount, Show, type Component } from "solid-js";
import { buildDraftKey, useDraft } from "@knime-orchestador/feature-kit";
import { DraftOffer, toast } from "@knime-orchestador/feature-kit/ui";
import { mappingsChanged } from "../explorerCache";
import { counted, t } from "../i18n";
import { watchMap } from "../mapWatch";
import { mapFormApi, type ProposalOut } from "./api";
import { BucketChoice } from "./BucketChoice";
import { ColumnRow } from "./ColumnRow";
import { KeyCheck } from "./KeyCheck";
import { keyAllowsPublish, type KeyCheckPhase } from "./keyCounts";
import type { NewTable } from "./host";
import {
  bucketFor,
  choices,
  counts,
  fromProposal,
  reproposed,
  offeredOwners,
  restoredState,
  toggled,
  type NewTableState,
} from "./newTable";
import { refusal } from "./refusal";

/** The table's switches: dashboard, owners' link, accuracy and timeliness. */
/** How a files source's table may load (decision 0114). */
const FILE_LOADS = ["snapshot", "replace", "incremental"] as const;

const TableOptions: Component<{
  p: ProposalOut;
  s: NewTableState;
  set: (patch: Partial<NewTableState>) => void;
}> = (props) => (
  <div class="qd-form-options">
    <BucketChoice p={props.p} bucket={props.s.bucket} set={(bucket) => props.set({ bucket })} />
    <Show when={props.p.files}>
      <label class="qd-field">
        <span>{t("quality:mapForm.load.label")}</span>
        <select
          value={props.s.load ?? "snapshot"}
          onChange={(e) => props.set({ load: e.currentTarget.value })}
        >
          <For each={FILE_LOADS}>
            {(l) => <option value={l}>{t(`quality:mapForm.load.${l}`)}</option>}
          </For>
        </select>
        <small>{t(`quality:mapForm.load.${props.s.load ?? "snapshot"}Hint`)}</small>
      </label>
    </Show>
    <label class="qd-check">
      <input
        type="checkbox"
        checked={props.s.dashboard}
        onChange={(e) => props.set({ dashboard: e.currentTarget.checked })}
      />
      {t("quality:mapForm.dashboard", { title: props.p.dashboard_title })}
      <small class="qd-hint"> {t("quality:mapForm.dashboardHint")}</small>
    </label>
    <Show when={props.p.owners}>
      {(o) => (
        <label class="qd-field">
          <span>{t("quality:mapForm.owners")}</span>
          <select
            value={props.s.ownersField ?? ""}
            onChange={(e) => props.set({ ownersField: e.currentTarget.value || null })}
          >
            {/* Each option says whether it is chosen: the select's own value,
                set before its options exist, showed a blank box while a
                proposed field was chosen. */}
            <option value="" selected={!props.s.ownersField}>
              {t("quality:mapForm.ownersNone")}
            </option>
            <For each={o().candidates}>
              {(f) => (
                <option value={f} selected={props.s.ownersField === f}>
                  {f}
                </option>
              )}
            </For>
          </select>
          <small>{t("quality:mapForm.ownersHint", { directory: o().directory })}</small>
        </label>
      )}
    </Show>
    <Show when={props.p.accuracy.length > 0}>
      <label class="qd-check">
        <input
          type="checkbox"
          checked={props.s.accuracy}
          onChange={(e) => props.set({ accuracy: e.currentTarget.checked })}
        />
        {t("quality:mapForm.accuracy", {
          pairs: props.p.accuracy.map((a) => `${a.income} / ${a.expenses}`).join(", "),
        })}
      </label>
    </Show>
    <Show when={props.p.timeliness}>
      {(tl) => (
        <label class="qd-check">
          <input
            type="checkbox"
            checked={props.s.timeliness}
            onChange={(e) => props.set({ timeliness: e.currentTarget.checked })}
          />
          {t("quality:mapForm.timeliness", {
            date: tl().date,
            days: tl().late_after_days,
            count: tl().late_after_days,
          })}
        </label>
      )}
    </Show>
  </div>
);

/** The columns' header; each column's class sets its width. */
const Head: Component = () => (
  <thead>
    <tr>
      <For each={["map", "column", "type", "key", "roles", "dimensions", "validations"]}>
        {(c) => <th class={`qd-map-col--${c}`}>{t(`quality:mapForm.col.${c}`)}</th>}
      </For>
    </tr>
  </thead>
);

/** One row per column of the proposal, as the person leaves it. */
const Columns: Component<{
  s: NewTableState;
  set: (patch: Partial<NewTableState>) => void;
  propose: (key: string[], negatives: string[]) => void;
}> = (props) => (
  <div class="qd-map-fields">
    <table class="table table--grid qd-table qd-map-table">
      <Head />
      <tbody>
        <For each={props.s.columns}>
          {(c, i) => (
            <ColumnRow
              c={c}
              inKey={props.s.key.includes(c.column)}
              negatives={props.s.negatives.includes(c.column)}
              onChange={(next) =>
                props.set({ columns: props.s.columns.map((x, j) => (j === i() ? next : x)) })
              }
              onKey={(on) => props.propose(toggled(props.s.key, c.column, on), props.s.negatives)}
              onNegatives={(on) =>
                props.propose(props.s.key, toggled(props.s.negatives, c.column, on))
              }
            />
          )}
        </For>
      </tbody>
    </table>
  </div>
);

/**
 * What the person chose and did not publish survives the session's end
 * (`useDraft`; the proposal itself is asked again, not kept). A restored
 * key or "Admite negativos" asks for the proposal again.
 */
function newTableDraft(
  props: { table: NewTable; onClose: () => void },
  s: () => NewTableState | undefined,
  setS: (next: NewTableState) => void,
  propose: (key: string[], negatives: string[]) => Promise<void>,
) {
  const key = buildDraftKey("/quality/map", "new", props.table.dataset);
  const draft = useDraft(key, () => s() ?? {}, {
    exclude: ["columns.proposal"],
    // Counted from the first proposal.
    ready: () => s() !== undefined,
    restore: (kept) => {
      const was = s();
      if (!was) return;
      const next = restoredState(was, kept as Partial<NewTableState>);
      setS(next);
      const same = (a: string[], b: string[]) => a.join("\n") === b.join("\n");
      if (!same(next.key, was.key) || !same(next.negatives, was.negatives))
        void propose(next.key, next.negatives);
    },
  });
  const cancel = () => {
    void draft.done();
    props.onClose();
  };
  return { draft, cancel };
}

/** Why Publicar waits, when it does: the key's check not ended yet (ruling of 2026-12-28). */
function publishWaits(k: KeyCheckPhase): string | undefined {
  if (keyAllowsPublish(k)) return undefined;
  return k.phase === "error"
    ? t("quality:mapForm.keyCheck.publishAfterError")
    : t("quality:mapForm.keyCheck.publishWaits");
}

/**
 * The form's foot: what is published, Cancel, and Publicar, disabled with
 * its reason while the key's check runs; repeated keys said beside it.
 */
const Actions: Component<{
  s: NewTableState;
  busy: boolean;
  keyPhase: KeyCheckPhase;
  cancel: () => void;
  publish: () => void;
}> = (props) => {
  const waits = () => publishWaits(props.keyPhase);
  const repeated = () => props.keyPhase.phase === "ended" && props.keyPhase.repeated;
  return (
    <div class="qd-actions">
      <span class="qd-hint">
        {t("quality:mapForm.summary", {
          fields: counted("fields", counts(props.s).fields),
          validations: counted("validations", counts(props.s).validations),
        })}
      </span>
      <button type="button" class="fk-btn" onClick={() => props.cancel()}>
        {t("quality:common.cancel")}
      </button>
      <Show when={waits()}>
        {(why) => (
          <span class="qd-hint" role="status" data-testid="publish-waits">
            {why()}
          </span>
        )}
      </Show>
      <Show when={!waits() && repeated()}>
        <span class="qd-warning" role="status" data-testid="publish-repeated">
          ⚠ {t("quality:mapForm.keyCheck.publishRepeated")}
        </span>
      </Show>
      <button
        type="button"
        class="fk-btn fk-btn--primary"
        disabled={props.busy || counts(props.s).fields === 0 || waits() !== undefined}
        title={waits()}
        onClick={() => props.publish()}
      >
        {props.busy ? t("quality:mapForm.publishing") : t("quality:mapForm.publish")}
      </button>
    </div>
  );
};

/**
 * A new table's form (decision 0111, point 3): the server's proposal for
 * the map's sample, one row per column, published with what the person
 * kept. A changed key or "Admite negativos" asks for the proposal again.
 */
export const NewTableForm: Component<{ table: NewTable; onClose: () => void }> = (props) => {
  const [p, setP] = createSignal<ProposalOut>();
  const [s, setS] = createSignal<NewTableState>();
  const [error, setError] = createSignal<string>();
  const [busy, setBusy] = createSignal(false);
  const [keyPhase, setKeyPhase] = createSignal<KeyCheckPhase>({ phase: "none" });
  const set = (patch: Partial<NewTableState>) => setS((was) => was && { ...was, ...patch });
  /** The key as published: its mapped columns only (as `choices` sends it). */
  const publishedKey = () => choices(s()!).key ?? [];
  const waitsFor = () => publishWaits(keyPhase());

  onMount(async () => {
    try {
      const first = await mapFormApi.proposal(props.table.job, null, []);
      setP(first);
      setS(fromProposal(first));
    } catch (err) {
      setError(refusal(err));
    }
  });

  const propose = async (key: string[], negatives: string[]) => {
    const was = s();
    if (!was) return;
    setBusy(true);
    try {
      const again = await mapFormApi.proposal(props.table.job, key, negatives);
      setP(again);
      setS({ ...reproposed(was, again), key, negatives });
    } catch (err) {
      setError(refusal(err));
    } finally {
      setBusy(false);
    }
  };

  const { draft, cancel } = newTableDraft(props, s, setS, propose);

  const publish = async () => {
    const now = s();
    if (!now || waitsFor()) return;
    setBusy(true);
    setError(undefined);
    try {
      const bucket = bucketFor(p()!, now.bucket);
      const ownersField = offeredOwners(p()!, now.ownersField);
      const out = await mapFormApi.publish(
        props.table.job,
        choices({ ...now, bucket, ownersField }),
      );
      const text = t(`quality:mapForm.published.${out.rules === "live" ? "live" : "draft"}`, {
        dataset: out.dataset,
      });
      // Kept until the first cut is evaluated (or fails): that toast follows.
      const shown = toast("success", text, undefined, null);
      mappingsChanged();
      watchMap(props.table.job, out.dataset, props.table.source, props.table.table, shown);
      await draft.done();
      props.onClose();
    } catch (err) {
      setError(refusal(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div class="qd-map-form">
      <p class="qd-hint">{t("quality:mapForm.intro")}</p>
      <DraftOffer draft={draft} />
      <Show when={p() && s()} fallback={<p>{error() ?? t("quality:mapForm.loading")}</p>}>
        <TableOptions p={p()!} s={s()!} set={set} />
        <Show when={p()!.files && publishedKey().length > 0}>
          <p class="qd-hint qd-key-files" data-testid="key-files-note">
            {t("quality:mapForm.keyFiles")}
          </p>
        </Show>
        <KeyCheck
          keyFields={publishedKey()}
          files={p()!.files}
          ask={(key) => mapFormApi.checkMapKey(props.table.job, key)}
          onPhase={setKeyPhase}
        />
        <Columns s={s()!} set={set} propose={(k, n) => void propose(k, n)} />
        <Show when={error()}>{(e) => <p class="qd-error">{e()}</p>}</Show>
        <Actions
          s={s()!}
          busy={busy()}
          keyPhase={keyPhase()}
          cancel={cancel}
          publish={() => void publish()}
        />
      </Show>
    </div>
  );
};
