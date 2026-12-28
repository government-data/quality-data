import {
  createEffect,
  For,
  Match,
  on,
  onMount,
  Show,
  Switch,
  type Component,
  type JSX,
} from "solid-js";
import { useSearchParams } from "@solidjs/router";
import type { CutOut } from "./api";
import type { Step } from "./filesFlow";
import {
  askedTab,
  askTab,
  chosenTab,
  defaultTab,
  flowTabs,
  FLOW_TABS,
  tabFrom,
  TEXT_KEY,
  type FlowTab,
  type TabState,
  type TabStatus,
} from "./filesTabs";
import { FilesStepCut } from "./FilesStepCut";
import { FilesStepFiles } from "./FilesStepFiles";
import { FilesStepLocation } from "./FilesStepLocation";
import { FilesStepSets } from "./FilesStepSets";
import { FilesStepTables } from "./FilesStepTables";
import { t } from "./i18n";
import type { Rights } from "./SourceFilesPage";
import type { Overview } from "./setsApi";
import { Tabs } from "./Tabs";

/** A tab's mark: done, something missing there, or waiting. */
const MARK: Record<TabStatus, string> = { done: "✔", attention: "⚠", waiting: "○" };

const PREFIX = "qd-flow";

/** A step's title, by its tab. */
const titleOf = (id: FlowTab) => t(`quality:flow.${TEXT_KEY[id]}.title`);

/** What a step says is missing, in words. */
const missingOf = (id: FlowTab, s: Step) =>
  s.state === "missing" ? t(`quality:flow.${TEXT_KEY[id]}.missing.${s.need}`) : "";

/** A step's state as a pill: its mark and its word. */
const StatusPill: Component<{ status: TabStatus }> = (props) => (
  <span class={`qd-flow-status qd-flow-status--${props.status}`}>
    <span aria-hidden="true">{MARK[props.status]}</span> {t(`quality:flow.status.${props.status}`)}
  </span>
);

/**
 * A step's panel: its number and title, its state, what is missing, and
 * (when it waits for an earlier step) the way to that step.
 */
const Panel: Component<{
  tab: TabState;
  n: number;
  choose: (id: FlowTab) => void;
  children: JSX.Element;
}> = (props) => (
  <div
    class={`qd-flow-panel qd-flow-panel--${props.tab.status}`}
    role="tabpanel"
    id={`${PREFIX}-panel-${props.tab.id}`}
    aria-labelledby={`${PREFIX}-tab-${props.tab.id}`}
    tabindex="0"
  >
    <header class="qd-flow-panel__head">
      <h2>
        {props.n}. {titleOf(props.tab.id)}
      </h2>
      <StatusPill status={props.tab.status} />
      <Show when={props.tab.step.state === "missing"}>
        <small class="qd-flow-panel__missing">{missingOf(props.tab.id, props.tab.step)}</small>
      </Show>
    </header>
    <Show when={props.tab.after}>
      {(after) => (
        <p class="qd-flow-after">
          {t("quality:flow.after", { step: titleOf(after()) })}{" "}
          <button type="button" class="fk-btn fk-btn--sm" onClick={() => props.choose(after())}>
            {t("quality:flow.goTo", { step: titleOf(after()) })}
          </button>
        </p>
      )}
    </Show>
    <div class="qd-flow-panel__body">{props.children}</div>
  </div>
);

export interface FlowProps {
  o: Overview;
  source: string;
  rights: Rights;
  cuts: ReadonlyMap<string, string | undefined>;
  newest: () => ReadonlyMap<string, CutOut | undefined> | undefined;
  again: () => void;
}

/** A step's content, by its tab. */
const Body: Component<FlowProps & { id: FlowTab; location: Step }> = (props) => (
  <Switch>
    <Match when={props.id === "ubicacion"}>
      <FilesStepLocation
        o={props.o}
        step={props.location}
        rights={props.rights}
        again={props.again}
      />
    </Match>
    <Match when={props.id === "archivos"}>
      <FilesStepFiles o={props.o} source={props.source} rights={props.rights} again={props.again} />
    </Match>
    <Match when={props.id === "conjuntos"}>
      <FilesStepSets o={props.o} source={props.source} rights={props.rights} again={props.again} />
    </Match>
    <Match when={props.id === "tablas"}>
      <FilesStepTables
        o={props.o}
        source={props.source}
        rights={props.rights}
        ready={props.location.state === "done"}
        again={props.again}
      />
    </Match>
    <Match when={props.id === "publicar"}>
      <FilesStepCut o={props.o} rights={props.rights} cuts={props.newest} />
    </Match>
  </Switch>
);

/**
 * A files source's steps as tabs (decision 0114, amendment of 2026-12-24),
 * each marked done, missing something or waiting. The tab shown is kept in
 * the address (`?tab=`): reload, links and Back keep it. With none named,
 * the first step that needs someone's action is written there once (a step
 * done meanwhile does not move the page). Other parts of the page ask for a
 * tab with `askTab`.
 */
export const FilesFlowTabs: Component<FlowProps> = (props) => {
  const [search, setSearch] = useSearchParams<{ tab?: string }>();
  const tabs = () => flowTabs(props.o, props.cuts);
  const current = () => chosenTab(search.tab, tabs());
  const choose = (id: FlowTab) => {
    if (id !== current()) setSearch({ tab: id });
  };
  onMount(() => {
    if (!tabFrom(search.tab)) setSearch({ tab: defaultTab(tabs()) }, { replace: true });
  });
  createEffect(
    on(askedTab, (asked) => {
      if (!asked) return;
      choose(asked);
      askTab(undefined);
    }),
  );
  const tabOf = (id: FlowTab) => tabs().find((s) => s.id === id)!;
  return (
    <>
      <Tabs
        idPrefix={PREFIX}
        label={t("quality:flow.tabs")}
        tabs={tabs().map((s, i) => ({
          id: s.id,
          label: `${i + 1}. ${titleOf(s.id)}`,
          class: `qd-flow-tab qd-flow-tab--${s.status}`,
          title: t("quality:flow.tabTitle", {
            step: titleOf(s.id),
            state: missingOf(s.id, s.step) || t(`quality:flow.status.${s.status}`),
          }),
          mark: (
            <span class="qd-flow-tab__mark" aria-hidden="true">
              {MARK[s.status]}
            </span>
          ),
        }))}
        current={current()}
        onChoose={(id) => choose(id as FlowTab)}
      />
      <For each={[...FLOW_TABS]}>
        {(id, i) => (
          <Show when={current() === id}>
            <Panel tab={tabOf(id)} n={i() + 1} choose={choose}>
              <Body
                o={props.o}
                source={props.source}
                rights={props.rights}
                cuts={props.cuts}
                newest={props.newest}
                again={props.again}
                id={id}
                location={tabOf("ubicacion").step}
              />
            </Panel>
          </Show>
        )}
      </For>
    </>
  );
};
