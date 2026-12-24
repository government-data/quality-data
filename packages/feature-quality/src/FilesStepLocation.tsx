import { createResource, createSignal, Show, type Component } from "solid-js";
import { ConfirmDialog } from "@knime-orchestador/feature-kit/ui";
import { LAKE_SETTINGS } from "./BucketHelp";
import type { Step } from "./filesFlow";
import { refusalOf } from "./filesApi";
import { t } from "./i18n";
import type { Rights } from "./SourceFilesPage";
import { lakeMarks, type Overview } from "./setsApi";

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
  // Marked in the core already, its catalogs not made yet: said, no button.
  const [inCore] = createResource(
    () => (props.rights.marks && need() === "layers" ? props.o.bucket : undefined),
    (b) => lakeMarks.marked(b).catch(() => false),
  );
  const preparing = () => marked() || inCore() === true;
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
      setFailed(refusalOf(e) ?? "unavailable");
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
      <Show when={need()}>
        {(n) => (
          <>
            <p class="qd-error">
              {t(`quality:flow.location.why.${n()}`, { bucket: props.o.bucket ?? "" })}
            </p>
            <Show
              when={props.rights.marks || preparing()}
              fallback={
                <p class="qd-hint">
                  {t("quality:flow.location.askAdmin")}{" "}
                  <a href={LAKE_SETTINGS} target="_top">
                    {t("quality:flow.location.settings")}
                  </a>
                </p>
              }
            >
              <Show when={!preparing()}>
                <button
                  type="button"
                  class="fk-btn fk-btn--primary"
                  onClick={() => setAsking(true)}
                >
                  {t("quality:flow.location.mark")}
                </button>
              </Show>
            </Show>
          </>
        )}
      </Show>
      <Show when={preparing() && need() === "layers"}>
        <p class="qd-hint">{t("quality:flow.location.catalogs")}</p>
      </Show>
      <Show when={failed()}>
        {(code) => (
          <p class="qd-error">
            {t("quality:flow.location.refused", { code: code() })}{" "}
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
        confirmLabel={t("quality:flow.location.mark")}
        pendingLabel={t("quality:flow.location.marking")}
        pending={busy()}
        onCancel={() => setAsking(false)}
        onConfirm={() => void mark()}
      />
    </>
  );
};
