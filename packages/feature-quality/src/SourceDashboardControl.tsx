import {
  createEffect,
  createResource,
  createSignal,
  onCleanup,
  Show,
  type Component,
} from "solid-js";
import { confirmAction, Status, type Tone } from "@knime-orchestador/feature-kit/ui";
import { opensBi, sourceDashboard } from "./biLink";
import { t } from "./i18n";
import { LoadFailed, notify, warn } from "./Notify";
import {
  forgetSourceDashboards,
  settling,
  sourceDashboardApi,
  type SourceDashboardState,
  type SourceDashboardView,
} from "./sourceDashboardApi";

/** How often a dashboard on its way (being made or removed) is asked again. */
const EVERY_MS = 5000;

/** Each state's pill tone. */
const TONE: Record<SourceDashboardState, Tone> = {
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

/**
 * A source's quality dashboard (decision 0116), where it is switched on
 * or off: its state (off, no table mapped, being made, ready, failed,
 * being removed), _Activar_ / _Desactivar_ for whoever manages the source
 * (switching off asks first: BI removes the dashboard), and, once ready,
 * the link to it in BI's frame. Asked again while it is on its way.
 * `compact` is the sources' table's cell: the pill, the button and the link.
 */
export const SourceDashboardControl: Component<{ source: string; compact?: boolean }> = (props) => {
  const [view, { refetch, mutate }] = createResource(() => props.source, sourceDashboardApi.view);
  const [bi] = createResource(opensBi);
  const [busy, setBusy] = createSignal(false);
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
    mutate({ ...v, shown, state: shown ? "creating" : "removing" });
    forgetSourceDashboards();
    void refetch();
  };
  const switchOn = async (v: SourceDashboardView) => {
    setBusy(true);
    try {
      await sourceDashboardApi.save(props.source, true);
      saved(v, true);
      notify(t("quality:sourceDashboard.savedOn"));
    } catch {
      warn(t("quality:common.saveError"));
    } finally {
      setBusy(false);
    }
  };
  const switchOff = async (v: SourceDashboardView) => {
    if (!(await askOff(props.source, v.title))) return;
    saved(v, false);
    notify(t("quality:sourceDashboard.savedOff"));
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
                tone={TONE[v().state]}
                label={t(`quality:sourceDashboard.state.${v().state}`)}
              />
              <Show when={v().manages}>
                <Show
                  when={v().shown}
                  fallback={
                    <button
                      type="button"
                      class="fk-btn fk-btn--sm fk-btn--primary"
                      disabled={busy()}
                      onClick={() => void switchOn(v())}
                    >
                      {t("quality:sourceDashboard.switchOn")}
                    </button>
                  }
                >
                  <button
                    type="button"
                    class="fk-btn fk-btn--sm"
                    disabled={busy()}
                    onClick={() => void switchOff(v())}
                  >
                    {t("quality:sourceDashboard.switchOff")}
                  </button>
                </Show>
              </Show>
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
