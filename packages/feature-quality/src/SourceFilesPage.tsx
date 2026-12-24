import "./quality.css";
import { createResource, onCleanup, Show, type Component, type JSX } from "solid-js";
import { A, useParams } from "@solidjs/router";
import { may, type CutOut } from "./api";
import { who } from "./explorerCache";
import { cutStep, filesStep, locationStep, setsStep, tablesStep, type Step } from "./filesFlow";
import { FilesStepCut, useCutStates } from "./FilesStepCut";
import { FilesStepFiles } from "./FilesStepFiles";
import { FilesStepLocation } from "./FilesStepLocation";
import { FilesStepSets } from "./FilesStepSets";
import { FilesStepTables } from "./FilesStepTables";
import { t } from "./i18n";
import { LoadFailed } from "./Notify";
import { setsApi, type Overview } from "./setsApi";

/** How often the page asks again (a listing, a check, a map or a cut on its way). */
const EVERY_MS = 5000;

/** A step: its number, title, state (✔ done / ⚠ what is missing) and body. */
export const StepBox: Component<{
  n: number;
  title: string;
  step: Step;
  /** What the step says is missing, in words. */
  missing?: string;
  children: JSX.Element;
}> = (props) => (
  <section
    class="qd-flow-step"
    classList={{ "qd-flow-step--done": props.step.state === "done" }}
    aria-labelledby={`qd-flow-step-${props.n}`}
  >
    <h2 id={`qd-flow-step-${props.n}`} class="qd-flow-step__title">
      <span class="qd-flow-step__mark" aria-hidden="true">
        {props.step.state === "done" ? "✔" : "⚠"}
      </span>{" "}
      {props.n}. {props.title}
      <small class="qd-flow-step__state">
        {props.step.state === "done" ? t("quality:flow.done") : props.missing}
      </small>
    </h2>
    {props.children}
  </section>
);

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
 * steps from where its files are to its first cut, each done or saying
 * what is missing with the button that fixes it. It replaces the source's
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
  const timer = setInterval(again, EVERY_MS);
  onCleanup(() => clearInterval(timer));
  return (
    <section class="feature qd-page qd-flow">
      <p class="qd-hint">
        <A href="/quality/sources">{t("quality:flow.back")}</A>
      </p>
      <h1>{t("quality:flow.title", { source: source() })}</h1>
      <p class="qd-hint">{t("quality:flow.intro")}</p>
      <LoadFailed when={o.error} />
      <Show when={o.latest}>
        {(ov) => (
          <Steps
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

const Steps: Component<{
  o: Overview;
  source: string;
  rights: Rights;
  cuts: ReadonlyMap<string, string | undefined>;
  newest: () => ReadonlyMap<string, CutOut | undefined> | undefined;
  again: () => void;
}> = (props) => {
  const missing = (key: string, s: Step) =>
    s.state === "missing" ? t(`quality:flow.${key}.missing.${s.need}`) : "";
  const location = () => locationStep(props.o);
  const files = () => filesStep(props.o);
  const sets = () => setsStep(props.o);
  const tables = () => tablesStep(props.o);
  const cut = () => cutStep(props.o, props.cuts);
  return (
    <>
      <StepBox
        n={1}
        title={t("quality:flow.location.title")}
        step={location()}
        missing={missing("location", location())}
      >
        <FilesStepLocation
          o={props.o}
          step={location()}
          rights={props.rights}
          again={props.again}
        />
      </StepBox>
      <StepBox
        n={2}
        title={t("quality:flow.files.title")}
        step={files()}
        missing={missing("files", files())}
      >
        <FilesStepFiles
          o={props.o}
          source={props.source}
          rights={props.rights}
          again={props.again}
        />
      </StepBox>
      <StepBox
        n={3}
        title={t("quality:flow.sets.title")}
        step={sets()}
        missing={missing("sets", sets())}
      >
        <FilesStepSets
          o={props.o}
          source={props.source}
          rights={props.rights}
          again={props.again}
        />
      </StepBox>
      <StepBox
        n={4}
        title={t("quality:flow.tables.title")}
        step={tables()}
        missing={missing("tables", tables())}
      >
        <FilesStepTables
          o={props.o}
          source={props.source}
          rights={props.rights}
          ready={location().state === "done"}
          again={props.again}
        />
      </StepBox>
      <StepBox
        n={5}
        title={t("quality:flow.cut.title")}
        step={cut()}
        missing={missing("cut", cut())}
      >
        <FilesStepCut o={props.o} rights={props.rights} cuts={props.newest} />
      </StepBox>
    </>
  );
};
