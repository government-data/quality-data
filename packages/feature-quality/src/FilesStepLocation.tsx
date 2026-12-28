import { createSignal, Show, type Component } from "solid-js";
import { ConfirmDialog } from "@knime-orchestador/feature-kit/ui";
import { LAKE_SETTINGS } from "./BucketHelp";
import { layersBar, LAYERS_STAGES, type LayersBar, type Step } from "./filesFlow";
import { failText } from "./reason";
import { t } from "./i18n";
import type { Rights } from "./SourceFilesPage";
import { lakeMarks, type Overview } from "./setsApi";
import { formatDateTime } from "@knime-orchestador/i18n";

/** What marking a bucket for layers implies, a line each (as Settings → Lake says). */
const LAYERS_DETAILS = ["key", "versions", "lifecycle", "unmark", "ready"];

/** Where the files are, in words. */
function whereText(o: Overview): string {
  if (o.location === "landing") return t("quality:flow.location.landing");
  const prefix = o.prefix ? t("quality:flow.location.prefix", { prefix: o.prefix }) : "";
  return t(`quality:flow.location.${o.location === "s3" ? "s3" : "lake"}`, {
    bucket: o.bucket ?? "",
    prefix,
  });
}

/**
 * Step 1, where the files are (decision 0114, amendment of 2026-12-24): a
 * lake bucket must be a data bucket marked for layers, the files' datasets'
 * layers going to the same bucket. Whoever may mark it (Settings → Lake)
 * does it here, after a confirmation saying what it changes; anyone else is
 * told who must and where.
 */
export const FilesStepLocation: Component<{
  o: Overview;
  step: Step;
  rights: Rights;
  again: () => void;
}> = (props) => {
  const [asking, setAsking] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [failed, setFailed] = createSignal<string>();
  const [marked, setMarked] = createSignal(false);
  const need = () => (props.step.state === "missing" ? props.step.need : undefined);
  // Not marked (or not a data bucket): said, with the way to mark it.
  const unmarked = () => (need() === "data" || need() === "layers") && !marked();
  const bar = () => layersBar(props.o, marked());
  const mark = async () => {
    const bucket = props.o.bucket;
    if (!bucket) return;
    setBusy(true);
    setFailed(undefined);
    try {
      if (need() === "data") await lakeMarks.dataBucket(bucket);
      await lakeMarks.layers(bucket);
      setMarked(true);
      setAsking(false);
      props.again();
    } catch (e) {
      setFailed(failText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <p>{whereText(props.o)}</p>
      <Show when={props.o.location !== "landing"}>
        <p class="qd-hint">{t(`quality:flow.location.events.${props.o.events ?? "listing"}`)}</p>
      </Show>
      <Show when={unmarked() && need()}>
        {(n) => (
          <>
            <p class="qd-error">
              {t(`quality:flow.location.why.${n()}`, { bucket: props.o.bucket ?? "" })}
            </p>
            <Show
              when={props.rights.marks}
              fallback={
                <p class="qd-hint">
                  {t("quality:flow.location.askAdmin")}{" "}
                  <a href={LAKE_SETTINGS} target="_top">
                    {t("quality:flow.location.settings")}
                  </a>
                </p>
              }
            >
              <button type="button" class="fk-btn fk-btn--primary" onClick={() => setAsking(true)}>
                {t("quality:flow.location.mark")}
              </button>
            </Show>
          </>
        )}
      </Show>
      <Show when={bar()}>{(b) => <PreparingBar bar={b()} bucket={props.o.bucket ?? ""} />}</Show>
      <Show when={!asking() && failed()}>
        {(why) => (
          <p class="qd-error">
            {t("quality:flow.location.refused", { why: why() })}{" "}
            <a href={LAKE_SETTINGS} target="_top">
              {t("quality:flow.location.settings")}
            </a>
          </p>
        )}
      </Show>
      <ConfirmDialog
        open={asking()}
        title={t("quality:flow.location.confirmTitle", { bucket: props.o.bucket ?? "" })}
        message={t("quality:flow.location.confirm", { bucket: props.o.bucket ?? "" })}
        details={LAYERS_DETAILS.map((k) => t(`quality:flow.location.confirmDetails.${k}`))}
        confirmLabel={t("quality:flow.location.mark")}
        pendingLabel={t("quality:flow.location.marking")}
        tone="normal"
        pending={busy()}
        error={failed() && t("quality:flow.location.refused", { why: failed() })}
        onCancel={() => {
          setAsking(false);
          setFailed(undefined);
        }}
        onConfirm={() => void mark()}
      />
    </>
  );
};

/**
 * A bucket the platform is preparing for layers: the stages done as a bar,
 * the one under way named under it, and a failed try said (it is tried
 * again by itself).
 */
const PreparingBar: Component<{ bar: LayersBar; bucket: string }> = (props) => {
  const label = () => t(`quality:flow.location.stage.${props.bar.stage}`, { bucket: props.bucket });
  const step = () =>
    t("quality:flow.location.stageOf", {
      n: LAYERS_STAGES.indexOf(props.bar.stage as never) + 1,
      total: LAYERS_STAGES.length,
    });
  return (
    <div class={`qd-prep${props.bar.failedAt ? " qd-prep--warn" : ""}`}>
      <p class="qd-hint">{t("quality:flow.location.catalogs")}</p>
      <div
        class="qd-prep__bar"
        role="progressbar"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={props.bar.percent}
        aria-valuetext={label()}
      >
        <div class="qd-prep__done" style={{ width: `${props.bar.percent}%` }} />
        <div
          class="qd-prep__now"
          style={{
            left: `${props.bar.percent}%`,
            width: `${100 / LAYERS_STAGES.length}%`,
          }}
        />
      </div>
      <p class="qd-prep__stage">
        <strong>{label()}</strong> <span class="qd-hint">{step()}</span>
      </p>
      <Show when={props.bar.failedAt}>
        {(at) => (
          <p class="qd-hint">
            {t("quality:flow.location.failedTry", { at: formatDateTime(at()) })}
          </p>
        )}
      </Show>
    </div>
  );
};
