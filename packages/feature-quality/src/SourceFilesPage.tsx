import "./quality.css";
import { createResource, onCleanup, Show, type Component } from "solid-js";
import { A, useParams } from "@solidjs/router";
import { may } from "./api";
import { who } from "./explorerCache";
import { FilesFlowTabs } from "./FilesFlowTabs";
import { useCutStates } from "./FilesStepCut";
import { t } from "./i18n";
import { LoadFailed } from "./Notify";
import { loadsPagePath } from "./loadsApi";
import { setsApi } from "./setsApi";
import { SourceDashboardControl } from "./SourceDashboardControl";
import { ExportSourceChanges } from "./mapForm/ExportSourceChanges";

/** How often the page asks again (a listing, a check, a map or a cut on its way). */
const EVERY_MS = 5000;

/** What a person may do on the page. */
export interface Rights {
  manages: boolean;
  lands: boolean;
  maps: boolean;
  /** May mark a lake bucket (Settings → Lake, `admin:ManageMachines`). */
  marks: boolean;
}

/**
 * A files source's page (decision 0114, amendment of 2026-12-24): its
 * steps from where its files are to its first cut, one tab each, each done
 * or saying what is missing with the button that fixes it. It replaces the source's
 * "Files and formats" and "Map tables" dialogs.
 */
export const SourceFilesPage: Component = () => {
  const params = useParams<{ source: string }>();
  const source = () => decodeURIComponent(params.source);
  const [me] = createResource(who);
  const rights = (): Rights => ({
    manages: may(me(), "quality:ManageSources"),
    lands: may(me(), "quality:LandFiles"),
    maps: may(me(), "quality:ManageDatasets"),
    marks: may(me(), "admin:ManageMachines"),
  });
  const [o, { refetch }] = createResource(source, setsApi.overview);
  const [cuts, againCuts, newest] = useCutStates(() => o());
  const again = () => {
    void refetch();
    againCuts();
  };
  /** The sets' formats, as one key: the export list is read again when one is saved. */
  const formats = () =>
    (o.latest?.sets ?? []).map((s) => `${s.series}/${s.part}/${s.version}/${s.folder}`).join(",");
  const timer = setInterval(again, EVERY_MS);
  onCleanup(() => clearInterval(timer));
  return (
    <section class="feature qd-page qd-flow">
      <p class="qd-hint">
        <A class="link" href="/quality/sources">
          {t("quality:flow.back")}
        </A>
        {" · "}
        <A class="link" href={loadsPagePath(source())}>
          {t("quality:loads.menu")}
        </A>
      </p>
      <h1>{t("quality:flow.title", { source: source() })}</h1>
      <p class="qd-hint">{t("quality:flow.intro")}</p>
      <section class="card qd-board-card" aria-label={t("quality:sourceDashboard.check")}>
        <strong>{t("quality:sourceDashboard.check")}</strong>
        <SourceDashboardControl source={source()} compact />
      </section>
      <LoadFailed when={o.error} />
      <ExportSourceChanges source={source()} version={formats()} />
      <Show when={o.latest}>
        {(ov) => (
          <FilesFlowTabs
            o={ov()}
            source={source()}
            rights={rights()}
            cuts={cuts()}
            newest={() => newest.latest}
            again={again}
          />
        )}
      </Show>
    </section>
  );
};
