import {
  createEffect,
  createResource,
  createSignal,
  onCleanup,
  Show,
  type Component,
} from "solid-js";
import { confirmAction, Status, type Tone } from "@knime-orchestador/feature-kit/ui";
import { QualityError } from "./apiCore";
import { opensBi, sourceDashboard } from "./biLink";
import { t } from "./i18n";
import { LoadFailed, notify, warn } from "./Notify";
import {
  checkedShare,
  forgetSourceDashboards,
  settling,
  sourceDashboardApi,
  type SourceDashboardState,
  type SourceDashboardView,
} from "./sourceDashboardApi";

/** How often a dashboard on its way (being made or removed) is asked again. */
const EVERY_MS = 5000;

/** Each state's pill tone. */
export const DASHBOARD_TONE: Record<SourceDashboardState, Tone> = {
  off: "neutral",
  no_datasets: "warning",
  creating: "neutral",
  ready: "good",
  failed: "critical",
  removing: "neutral",
};

/** Asks before switching it off (BI removes it) and, when confirmed, switches it off. */
const askOff = (source: string, title: string) =>
  confirmAction({
    title: t("quality:sourceDashboard.offTitle", { source }),
    message: t("quality:sourceDashboard.offMessage", { title }),
    details: [
      t("quality:sourceDashboard.offDetails.links"),
      t("quality:sourceDashboard.offDetails.data"),
      t("quality:sourceDashboard.offDetails.again"),
    ],
    confirmLabel: t("quality:sourceDashboard.switchOff"),
    pendingLabel: t("quality:sourceDashboard.switchingOff"),
    run: () => sourceDashboardApi.save(source, false),
    errorText: () => t("quality:common.saveError"),
  });

/** Why saving was refused, in the person's words. */
const refusal = (e: unknown) => {
  const body = e instanceof QualityError ? (e.body as { error?: string } | undefined) : undefined;
  return t(
    body?.error === "no_datasets" ? "quality:sourceDashboard.noTables" : "quality:common.saveError",
  );
};

/**
 * How many tables are checked, and for whoever manages the source
 * _Activar_ (every table; _Marcar todas_ once some are) and _Desactivar_
 * (every table unchecked, asking first: BI removes the dashboard).
 */
const SourceSwitches: Component<{
  source: string;
  view: SourceDashboardView;
  onSaved: (shown: boolean) => void;
}> = (props) => {
  const [busy, setBusy] = createSignal(false);
  const share = () => checkedShare(props.view);
  const switchOn = async () => {
    setBusy(true);
    try {
      await sourceDashboardApi.save(props.source, true);
      props.onSaved(true);
      notify(t("quality:sourceDashboard.savedOn"));
    } catch (e) {
      warn(refusal(e));
    } finally {
      setBusy(false);
    }
  };
  const switchOff = async () => {
    if (!(await askOff(props.source, props.view.title))) return;
    props.onSaved(false);
    notify(t("quality:sourceDashboard.savedOff"));
  };
  return (
    <>
      <Show when={share() !== "none"}>
        <small class="qd-hint" data-qd="source-dashboard-share">
          {t(`quality:sourceDashboard.share.${share()}`, {
            chosen: props.view.chosen.length,
            count: props.view.datasets.length,
          })}
        </small>
      </Show>
      <Show when={props.view.manages}>
        <Show when={share() !== "all" && props.view.datasets.length > 0}>
          <button
            type="button"
            class="fk-btn fk-btn--sm fk-btn--primary"
            disabled={busy()}
            onClick={() => void switchOn()}
          >
            {t(
              props.view.shown
                ? "quality:sourceDashboard.switchAll"
                : "quality:sourceDashboard.switchOn",
            )}
          </button>
        </Show>
        <Show when={props.view.shown}>
          <button
            type="button"
            class="fk-btn fk-btn--sm"
            disabled={busy()}
            onClick={() => void switchOff()}
          >
            {t("quality:sourceDashboard.switchOff")}
          </button>
        </Show>
      </Show>
    </>
  );
};

/**
 * A source's quality dashboard (decision 0116, checked per table): its
 * state (no table checked, checked tables no longer mapped, being made,
 * ready, failed, being removed), how many of its tables are checked, the
 * switches for whoever manages the source ([`SourceSwitches`]), and, once
 * ready, the link to it in BI's frame. Asked again while it is on its way.
 * `compact` is the sources' table's cell: the pill, the buttons and the link.
 */
export const SourceDashboardControl: Component<{ source: string; compact?: boolean }> = (props) => {
  const [view, { refetch, mutate }] = createResource(() => props.source, sourceDashboardApi.view);
  const [bi] = createResource(opensBi);
  const timer = setInterval(() => {
    if (settling(view.latest?.state) && !view.loading) void refetch();
  }, EVERY_MS);
  onCleanup(() => clearInterval(timer));
  // A state that moved (made, failed, removed): the tables' menus ask again.
  let seen: SourceDashboardState | undefined;
  createEffect(() => {
    const now = view.latest?.state;
    if (seen && now && now !== seen) forgetSourceDashboards();
    seen = now;
  });
  const saved = (v: SourceDashboardView, shown: boolean) => {
    mutate({
      ...v,
      shown,
      chosen: shown ? v.datasets : [],
      state: shown ? (v.state === "ready" ? "ready" : "creating") : "removing",
    });
    forgetSourceDashboards();
    void refetch();
  };
  return (
    <div class={props.compact ? "qd-board qd-board--compact" : "qd-board"}>
      <LoadFailed when={view.error} />
      <Show when={view.latest}>
        {(v) => (
          <>
            <Show when={!props.compact}>
              <p class="qd-hint">{t("quality:sourceDashboard.intro", { title: v().title })}</p>
            </Show>
            <div class="qd-actions-inline qd-board__row">
              <Status
                tone={DASHBOARD_TONE[v().state]}
                label={t(`quality:sourceDashboard.state.${v().state}`)}
              />
              <SourceSwitches
                source={props.source}
                view={v()}
                onSaved={(shown) => saved(v(), shown)}
              />
              <Show when={v().state === "ready" && bi()}>
                {(app) => (
                  <a class="qd-link" href={sourceDashboard(props.source, app())} target="_top">
                    {t("quality:sourceDashboard.open")}
                  </a>
                )}
              </Show>
            </div>
            <Show when={!props.compact}>
              <p class="qd-hint">{t(`quality:sourceDashboard.why.${v().state}`)}</p>
              <Show when={!v().manages}>
                <p class="qd-hint">{t("quality:sourceDashboard.readOnly")}</p>
              </Show>
            </Show>
          </>
        )}
      </Show>
    </div>
  );
};

/** The control in a source's form (_Editar_), under its own legend. */
export const SourceDashboardField: Component<{ source: string }> = (props) => (
  <fieldset class="qd-field qd-board-field">
    <legend>{t("quality:sourceDashboard.check")}</legend>
    <SourceDashboardControl source={props.source} compact />
  </fieldset>
);
