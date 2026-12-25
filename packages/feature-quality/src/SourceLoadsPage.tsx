import "./quality.css";
import "./loads.css";
import { createResource, For, Show, type Component } from "solid-js";
import { A, useParams } from "@solidjs/router";
import { lang } from "@knime-orchestador/i18n";
import { t } from "./i18n";
import { rows } from "./loads";
import { loadsApi } from "./loadsApi";
import { LoadsSeries } from "./LoadsSeries";
import { LoadsSettings } from "./LoadsSettings";
import { LoadFailed } from "./Notify";
import { ExportSourceChanges } from "./mapForm/ExportSourceChanges";

/**
 * A source's loads watched (decision 0115): each table's (or files set's)
 * loads against what it usually brings, its loads out of range to accept
 * or dismiss, the decisions taken, and the source's settings.
 */
export const SourceLoadsPage: Component = () => {
  const params = useParams<{ source: string }>();
  const source = () => decodeURIComponent(params.source);
  const [view, { refetch }] = createResource(source, loadsApi.view);
  const again = () => void refetch();
  const decided = () => (view.latest?.anomalies ?? []).filter((a) => a.state !== "open");
  return (
    <section class="feature qd-page qd-loads">
      <p class="qd-hint">
        <A class="link" href="/quality/sources">
          {t("quality:flow.back")}
        </A>
      </p>
      <h1>{t("quality:loads.title", { source: source() })}</h1>
      <p class="qd-hint">{t("quality:loads.intro")}</p>
      <LoadFailed when={view.error} />
      <Show when={view.latest}>
        {(v) => (
          <>
            <Show
              when={v().series.length > 0}
              fallback={<p class="qd-hint">{t("quality:loads.noSeries")}</p>}
            >
              <For each={v().series}>
                {(s) => (
                  <LoadsSeries
                    source={v().source}
                    s={s}
                    anomalies={v().anomalies.filter((a) => a.source_table === s.table)}
                    manages={v().manages}
                    onChanged={again}
                  />
                )}
              </For>
            </Show>
            <Show when={decided().length > 0}>
              <details class="card qd-loads-decided">
                <summary>{t("quality:loads.decided.title", { count: decided().length })}</summary>
                <div class="qd-scroll">
                  <table class="table qd-table">
                    <thead>
                      <tr>
                        <th>{t("quality:loads.col.table")}</th>
                        <th>{t("quality:loads.col.cut")}</th>
                        <th>{t("quality:loads.col.loaded")}</th>
                        <th>{t("quality:loads.col.decision")}</th>
                        <th>{t("quality:loads.col.by")}</th>
                        <th>{t("quality:loads.col.reason")}</th>
                      </tr>
                    </thead>
                    <tbody>
                      <For each={decided()}>
                        {(a) => (
                          <tr>
                            <td class="qd-mono">{a.source_table}</td>
                            <td>{a.cut}</td>
                            <td>{rows(a.rows_loaded, lang())}</td>
                            <td>{t(`quality:loads.decided.${a.state}`)}</td>
                            <td>{a.decided_by_email ?? a.decided_by ?? "—"}</td>
                            <td class="qd-wrap">{a.reason ?? ""}</td>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  </table>
                </div>
              </details>
            </Show>
            <LoadsSettings view={v()} onSaved={again} />
            <ExportSourceChanges source={v().source} version={v()} />
          </>
        )}
      </Show>
    </section>
  );
};
