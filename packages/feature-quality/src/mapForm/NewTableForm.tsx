import { createSignal, For, onMount, Show, type Component } from "solid-js";
import { toast } from "@knime-orchestador/feature-kit/ui";
import { mappingsChanged } from "../explorerCache";
import { t } from "../i18n";
import { watchMap } from "../mapWatch";
import { mapFormApi, type ProposalOut } from "./api";
import { ColumnRow } from "./ColumnRow";
import { KeyCheck } from "./KeyCheck";
import type { NewTable } from "./host";
import { choices, counts, fromProposal, reproposed, toggled, type NewTableState } from "./newTable";
import { refusal } from "./refusal";

/** The table's switches: dashboard, owners' link, accuracy and timeliness. */
const TableOptions: Component<{
  p: ProposalOut;
  s: NewTableState;
  set: (patch: Partial<NewTableState>) => void;
}> = (props) => (
  <div class="qd-form-options">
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
            <option value="">{t("quality:mapForm.ownersNone")}</option>
            <For each={o().candidates}>{(f) => <option value={f}>{f}</option>}</For>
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
          {t("quality:mapForm.timeliness", { date: tl().date, days: tl().late_after_days })}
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
  const set = (patch: Partial<NewTableState>) => setS((was) => was && { ...was, ...patch });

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

  const publish = async () => {
    const now = s();
    if (!now) return;
    setBusy(true);
    setError(undefined);
    try {
      const out = await mapFormApi.publish(props.table.job, choices(now));
      const text = t(`quality:mapForm.published.${out.rules === "live" ? "live" : "draft"}`, {
        dataset: out.dataset,
      });
      // Kept until the first cut is evaluated (or fails): that toast follows.
      const shown = toast("success", text, undefined, null);
      mappingsChanged();
      watchMap(props.table.job, out.dataset, props.table.source, props.table.table, shown);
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
      <Show when={p() && s()} fallback={<p>{error() ?? t("quality:mapForm.loading")}</p>}>
        <TableOptions p={p()!} s={s()!} set={set} />
        <KeyCheck
          keyFields={s()!.key}
          ask={(key) => mapFormApi.checkMapKey(props.table.job, key)}
        />
        <div class="qd-map-fields">
          <table class="table qd-table qd-map-table">
            <Head />
            <tbody>
              <For each={s()!.columns}>
                {(c, i) => (
                  <ColumnRow
                    c={c}
                    inKey={s()!.key.includes(c.column)}
                    negatives={s()!.negatives.includes(c.column)}
                    onChange={(next) =>
                      set({ columns: s()!.columns.map((x, j) => (j === i() ? next : x)) })
                    }
                    onKey={(on) => void propose(toggled(s()!.key, c.column, on), s()!.negatives)}
                    onNegatives={(on) =>
                      void propose(s()!.key, toggled(s()!.negatives, c.column, on))
                    }
                  />
                )}
              </For>
            </tbody>
          </table>
        </div>
        <Show when={error()}>{(e) => <p class="qd-error">{e()}</p>}</Show>
        <div class="qd-actions">
          <span class="qd-hint">{t("quality:mapForm.summary", counts(s()!))}</span>
          <button type="button" class="fk-btn" onClick={props.onClose}>
            {t("quality:common.cancel")}
          </button>
          <button
            type="button"
            class="fk-btn fk-btn--primary"
            disabled={busy() || counts(s()!).fields === 0}
            onClick={() => void publish()}
          >
            {busy() ? t("quality:mapForm.publishing") : t("quality:mapForm.publish")}
          </button>
        </div>
      </Show>
    </div>
  );
};
