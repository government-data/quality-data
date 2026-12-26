import { createSignal, For, Show, type Component } from "solid-js";
import { lang } from "@knime-orchestador/i18n";
import { Status } from "@knime-orchestador/feature-kit/ui";
import { QualityError } from "./apiCore";
import { t } from "./i18n";
import { rows, spark, took, verdictTone, zeroWhy } from "./loads";
import { loadsApi, type AnomalyRow, type LoadRow, type SeriesView } from "./loadsApi";
import { notify } from "./Notify";

const W = 320;
const H = 72;
/** The loads the table lists (the chart draws every one the API gave). */
const LISTED = 10;

const slotName = (slot: string) => t(`quality:loads.slot.${slot}`);
const verdictName = (v: string) => t(`quality:loads.verdict.${v}`);

/** The series' loads as a small chart: the band each was judged against, the rows, those out of range marked. */
const Spark: Component<{ s: SeriesView }> = (props) => {
  const sp = () => spark(props.s.loads, W, H);
  return (
    <svg
      class="qd-loads-spark"
      viewBox={`0 0 ${W} ${H}`}
      role="img"
      aria-label={t("quality:loads.chart", { table: props.s.table })}
    >
      <path class="qd-loads-spark__band" d={sp().band} />
      <path class="qd-loads-spark__line" d={sp().line} />
      <For each={sp().dots}>
        {(d) => (
          <circle
            class={d.out ? "qd-loads-spark__out" : "qd-loads-spark__dot"}
            cx={d.x}
            cy={d.y}
            r={d.out ? 4 : 2.5}
          >
            <title>
              {`${d.load.cut} · ${rows(d.load.rows_loaded, lang())} · ${verdictName(d.load.verdict)}`}
            </title>
          </circle>
        )}
      </For>
    </svg>
  );
};

/** A load out of range still open: accept it (it teaches) or dismiss it (it stays out). */
const OpenAnomaly: Component<{
  source: string;
  a: AnomalyRow;
  manages: boolean;
  onDecided: () => void;
}> = (props) => {
  const [reason, setReason] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const decide = async (what: "accept" | "dismiss") => {
    setBusy(true);
    try {
      await loadsApi.decide(props.source, props.a.id, what, reason());
      notify(t(`quality:loads.anomaly.${what}ed`));
      props.onDecided();
    } catch (e) {
      const why = e instanceof QualityError ? (e.body as { error?: string })?.error : undefined;
      notify(t("quality:loads.anomaly.refused", { why: why ?? "" }), true);
    } finally {
      setBusy(false);
    }
  };
  return (
    <li class="qd-loads-anomaly">
      <div>
        <Status tone="warning" label={t(`quality:loads.direction.${props.a.direction}`)} />{" "}
        {t("quality:loads.anomaly.what", {
          cut: props.a.cut,
          dataset: props.a.dataset,
          rows: rows(props.a.rows_loaded, lang()),
          count: Math.round(props.a.rows_loaded ?? 0),
        })}{" "}
        <Show when={props.a.expected_low != null && props.a.expected_high != null}>
          <small class="qd-hint">
            {t("quality:loads.anomaly.expected", {
              low: rows(props.a.expected_low, lang()),
              high: rows(props.a.expected_high, lang()),
            })}
          </small>
        </Show>
      </div>
      <Show when={props.manages}>
        <div class="qd-run">
          <input
            class="qd-loads-reason"
            maxLength={500}
            placeholder={t("quality:loads.anomaly.reason")}
            aria-label={t("quality:loads.anomaly.reason")}
            value={reason()}
            onInput={(e) => setReason(e.currentTarget.value)}
          />
          <button
            type="button"
            class="fk-btn fk-btn--sm fk-btn--primary"
            disabled={busy()}
            title={t("quality:loads.anomaly.acceptHint")}
            onClick={() => decide("accept")}
          >
            {t("quality:loads.anomaly.accept")}
          </button>
          <button
            type="button"
            class="fk-btn fk-btn--sm"
            disabled={busy()}
            title={t("quality:loads.anomaly.dismissHint")}
            onClick={() => decide("dismiss")}
          >
            {t("quality:loads.anomaly.dismiss")}
          </button>
        </div>
      </Show>
    </li>
  );
};

/** A series' newest loads, folded. */
const LoadsRuns: Component<{ loads: LoadRow[] }> = (props) => (
  <details class="qd-loads-runs">
    <summary>{t("quality:loads.runs", { count: props.loads.length })}</summary>
    <div class="qd-scroll">
      <table class="table qd-table">
        <thead>
          <tr>
            <th>{t("quality:loads.col.cut")}</th>
            <th>{t("quality:loads.col.dataset")}</th>
            <th>{t("quality:loads.col.loaded")}</th>
            <th>{t("quality:loads.col.rejected")}</th>
            <th>{t("quality:loads.col.expected")}</th>
            <th>{t("quality:loads.col.took")}</th>
            <th>{t("quality:loads.col.verdict")}</th>
          </tr>
        </thead>
        <tbody>
          <For each={props.loads.slice(0, LISTED)}>
            {(l) => (
              <tr>
                <td>{l.cut}</td>
                <td class="qd-mono">{l.dataset}</td>
                <td>{rows(l.rows_loaded, lang())}</td>
                <td>{rows(l.rows_rejected, lang())}</td>
                <td>
                  {l.expected_low == null
                    ? "—"
                    : `${rows(l.expected_low, lang())} – ${rows(l.expected_high, lang())}`}
                </td>
                <td>{took(l.duration_ms)}</td>
                <td>
                  <Status tone={verdictTone(l.verdict)} label={verdictName(l.verdict)} />
                </td>
              </tr>
            )}
          </For>
        </tbody>
      </table>
    </div>
  </details>
);

/**
 * One series of the source (decision 0115): a table, or a files set; its
 * loads drawn against the band each was judged by, the band its next load
 * faces, its loads out of range still open and its newest loads.
 */
export const LoadsSeries: Component<{
  source: string;
  s: SeriesView;
  anomalies: AnomalyRow[];
  manages: boolean;
  onChanged: () => void;
}> = (props) => {
  const open = () => props.anomalies.filter((a) => a.state === "open");
  const bands = () => Object.entries(props.s.bands);
  const zero = () => {
    const z = zeroWhy(props.s);
    return t("quality:loads.zero.label", {
      value: t(`quality:loads.zero.${z.value}`),
      why: t(`quality:loads.zero.${z.why}`),
    });
  };
  const state = () =>
    open().length > 0
      ? { tone: "warning" as const, label: t("quality:loads.open", { count: open().length }) }
      : bands().length === 0
        ? { tone: "neutral" as const, label: t("quality:loads.learning") }
        : { tone: "good" as const, label: t("quality:loads.inRange") };
  return (
    <div class="card qd-loads-series">
      <div class="qd-card-head">
        <h2 class="qd-mono">{props.s.table}</h2>
        <Show when={!props.s.mapped}>
          <small class="qd-hint">{t("quality:loads.notMapped")}</small>
        </Show>
        <Status tone={state().tone} label={state().label} />
      </div>
      <div class="qd-loads-body">
        <Show
          when={props.s.loads.length > 0}
          fallback={<p class="qd-hint">{t("quality:loads.noLoads")}</p>}
        >
          <Spark s={props.s} />
        </Show>
        <ul class="qd-loads-bands">
          <Show
            when={bands().length > 0}
            fallback={<li class="qd-hint">{t("quality:loads.noBand")}</li>}
          >
            <For each={bands()}>
              {([slot, [low, high]]) => (
                <li>
                  {t("quality:loads.band", {
                    slot: slotName(slot),
                    low: rows(low, lang()),
                    high: rows(high, lang()),
                    count: Math.round(high ?? 0),
                  })}
                </li>
              )}
            </For>
          </Show>
          <li class="qd-hint">{zero()}</li>
        </ul>
      </div>
      <Show when={open().length > 0}>
        <ul class="qd-loads-anomalies">
          <For each={open()}>
            {(a) => (
              <OpenAnomaly
                source={props.source}
                a={a}
                manages={props.manages}
                onDecided={props.onChanged}
              />
            )}
          </For>
        </ul>
      </Show>
      <Show when={props.s.loads.length > 0}>
        <LoadsRuns loads={props.s.loads} />
      </Show>
    </div>
  );
};
