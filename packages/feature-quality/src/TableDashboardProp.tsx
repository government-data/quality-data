import {
  createEffect,
  createResource,
  createSignal,
  onCleanup,
  Show,
  type Component,
} from "solid-js";
import { confirmAction, Status } from "@knime-orchestador/feature-kit/ui";
import { opensBi, sourceDashboard } from "./biLink";
import { t } from "./i18n";
import { notify, warn } from "./Notify";
import { Prop } from "./PropsTable";
import { DASHBOARD_TONE } from "./SourceDashboardControl";
import {
  forgetSourceDashboards,
  lastChecked,
  settling,
  sourceDashboardApi,
  type DatasetDashboardView,
  type SourceDashboardState,
} from "./sourceDashboardApi";

/** How often a table on its way into (or out of) the dashboard is asked again. */
const EVERY_MS = 5000;

/** Asks before unchecking the last table: BI removes the source's whole dashboard. */
const askLast = (v: DatasetDashboardView) =>
  confirmAction({
    title: t("quality:tableDashboard.lastTitle", { source: v.source }),
    message: t("quality:tableDashboard.lastMessage", { title: v.title }),
    details: [
      t("quality:sourceDashboard.offDetails.links"),
      t("quality:sourceDashboard.offDetails.data"),
      t("quality:sourceDashboard.offDetails.again"),
    ],
    confirmLabel: t("quality:tableDashboard.uncheck"),
    pendingLabel: t("quality:tableDashboard.saving"),
    run: () => sourceDashboardApi.saveTable(v.dataset, false),
    errorText: () => t("quality:common.saveError"),
  });

/**
 * A table's check «Tablero de calidad» (decision 0116, per table), on its
 * properties' Origen tab, for SQL and files sources alike: checked, its
 * source's dashboard «Calidad · <fuente>» shows it (the first table checked
 * makes the dashboard, the last unchecked removes it, asking first). Whoever
 * manages the source changes it; others read it. «Ver tablero» once BI
 * shows the table, for whoever may view its results.
 */
export const TableDashboardProp: Component<{ dataset: string }> = (props) => {
  const [view, { refetch, mutate }] = createResource(
    () => props.dataset,
    (d) => sourceDashboardApi.table(d).catch(() => undefined),
  );
  const [bi] = createResource(opensBi);
  const [busy, setBusy] = createSignal(false);
  const timer = setInterval(() => {
    if (settling(view.latest?.state) && !view.loading) void refetch();
  }, EVERY_MS);
  onCleanup(() => clearInterval(timer));
  // A state that moved (shown, failed, taken out): the tables' menus ask again.
  let seen: SourceDashboardState | undefined;
  createEffect(() => {
    const now = view.latest?.state;
    if (seen && now && now !== seen) forgetSourceDashboards();
    seen = now;
  });
  const saved = (v: DatasetDashboardView, shown: boolean) => {
    mutate({ ...v, shown, state: shown ? "creating" : "removing" });
    forgetSourceDashboards();
    void refetch();
    notify(t(shown ? "quality:tableDashboard.savedOn" : "quality:tableDashboard.savedOff"));
  };
  // The box goes back to what is saved when nothing was (the DOM moved alone).
  const toggle = async (v: DatasetDashboardView, box: HTMLInputElement) => {
    const shown = box.checked;
    if (!shown && lastChecked(v)) {
      if (await askLast(v)) saved(v, false);
      else box.checked = v.shown;
      return;
    }
    setBusy(true);
    try {
      await sourceDashboardApi.saveTable(v.dataset, shown);
      saved(v, shown);
    } catch {
      box.checked = v.shown;
      warn(t("quality:common.saveError"));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Show when={view.latest}>
      {(v) => (
        <Prop name={t("quality:tableDashboard.check")}>
          <div class="qd-board qd-table-board">
            <div class="qd-actions-inline qd-board__row">
              <label class="qd-check">
                <input
                  type="checkbox"
                  data-qd="table-dashboard-check"
                  checked={v().shown}
                  disabled={!v().manages || busy()}
                  onChange={(e) => void toggle(v(), e.currentTarget)}
                />{" "}
                {t("quality:tableDashboard.include", { title: v().title })}
              </label>
              <Show when={v().shown || v().state !== "off"}>
                <Status
                  tone={DASHBOARD_TONE[v().state]}
                  label={t(`quality:tableDashboard.state.${v().state}`)}
                />
              </Show>
              <Show when={v().state === "ready" && v().views && bi()}>
                {(app) => (
                  <a
                    class="qd-link"
                    data-qd="table-dashboard-open"
                    href={sourceDashboard(v().source, app(), v().dataset)}
                    target="_top"
                  >
                    {t("quality:tableDashboard.open")}
                  </a>
                )}
              </Show>
            </div>
            <small class="qd-hint">
              {t(`quality:tableDashboard.why.${v().state}`)}
              <Show when={!v().manages}> {t("quality:sourceDashboard.readOnly")}</Show>
            </small>
          </div>
        </Prop>
      )}
    </Show>
  );
};
