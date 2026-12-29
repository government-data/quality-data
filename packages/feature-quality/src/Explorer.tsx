import "./quality.css";
import { createResource, createSignal, For, onCleanup, Show, type Component } from "solid-js";
import { may, me, type Me, type DatasetOut, type DeclaredSource, type SourceView } from "./api";
import { fromUnseen, lakeOnly } from "./explorer";
import { followEngine } from "./engineFollow";
import { Branch } from "./Branch";
import { ColumnHistoryHost } from "./ColumnHistory";
import { ConsoleHost } from "./Console";
import { DeleteHost } from "./DeleteDialog";
import { RuleDeleteHost } from "./RuleDelete";
import { TreeMenuHost } from "./TreeMenu";
import { mappings } from "./explorerCache";
import { LakeDatasets } from "./DatasetBranch";
import { DeclaredBranch } from "./DeclaredBranch";
import { FilesHost } from "./FilesDialog";
import { MapDialog } from "./MapDialog";
import { MapTablesHost } from "./MapTablesDialog";
import { LakeIcon } from "./NavIcon";
import { LeftoversDialog } from "./LeftoversDialog";
import { openMenu } from "./TreeMenu";
import { ServerBranch } from "./ServerBranch";
import { NewSource, SourceActionsHost } from "./SourceActions";
import { t } from "./i18n";
import { LoadFailed, NoCatalog } from "./Notify";
import { datasetsOrNone, declaredOrNone, sourcesOrNone } from "./explorerLoad";
import { titleIfCut } from "./treeTitles";

/**
 * The datasets read from no source yet (decision 0108: the tree holds the
 * inputs, not the lake's layers): a dataset whose table is still to be
 * mapped, with its rules; shown only when there is one.
 */
const NoSource: Component<{ datasets: DatasetOut[]; query: string; pipelines: boolean }> = (
  props,
) => {
  const own = () => lakeOnly(props.datasets);
  return (
    <Show when={own().length}>
      <Branch
        id="lake/+own"
        class="qd-tree-source"
        open={!!props.query.trim()}
        label={
          <span>
            <span class="qd-tree-icon">
              <LakeIcon size={14} />
            </span>
            {t("quality:explorer.noSource")}
          </span>
        }
      >
        {() => <LakeDatasets datasets={own()} query={props.query} pipelines={props.pipelines} />}
      </Branch>
    </Show>
  );
};

/** The datasets the person may see whose source they may not open, by name. */
const UnseenSources: Component<{
  datasets: DatasetOut[];
  seen: string[];
  query: string;
  pipelines: boolean;
}> = (props) => {
  const theirs = () => fromUnseen(props.datasets, props.seen);
  return (
    <Show when={theirs().length}>
      <Branch
        id="lake/+unseen"
        class="qd-tree-source"
        open
        label={
          <span>
            <span class="qd-tree-icon">
              <LakeIcon size={14} />
            </span>
            {t("quality:explorer.unseenSources")}
          </span>
        }
      >
        {() => <LakeDatasets datasets={theirs()} query={props.query} pipelines={props.pipelines} />}
      </Branch>
    </Show>
  );
};

/**
 * What the lake holds: each source the person may open, each declared one,
 * the datasets read from no source, and those of sources they may not open.
 */
const InLake: Component<{
  sources: SourceView[];
  declared: DeclaredSource[];
  datasets: DatasetOut[];
  query: string;
  manages: boolean;
  lands: boolean;
  pipelines: boolean;
  maps: boolean;
  onMap: (source: string, table: string) => void;
  onChanged: () => void;
}> = (props) => (
  <>
    <For each={props.sources}>
      {(source) => (
        <ServerBranch
          source={source}
          datasets={props.datasets}
          query={props.query}
          manages={props.manages}
          lands={props.lands}
          pipelines={props.pipelines}
          maps={props.maps}
          onMap={(table) => props.onMap(source.name, table)}
          onChanged={props.onChanged}
        />
      )}
    </For>
    <For each={props.declared}>
      {(source) => (
        <DeclaredBranch
          source={source}
          datasets={props.datasets}
          query={props.query}
          pipelines={props.pipelines}
          onChanged={props.onChanged}
        />
      )}
    </For>
    <NoSource datasets={props.datasets} query={props.query} pipelines={props.pipelines} />
    <UnseenSources
      datasets={props.datasets}
      seen={[...props.sources, ...props.declared].map((s) => s.name)}
      query={props.query}
      pipelines={props.pipelines}
    />
  </>
);

/**
 * The explorer's lists, each asked only of whoever may read it (no refusal
 * behind the page): the sources (quality:ViewSources) and the datasets
 * (quality:ViewRules); the others get none, once what the person holds is
 * known.
 */
function explorerLists(who: () => Me | undefined) {
  const reads = (action: string) => {
    const w = who();
    return w ? (may(w, action) ? "yes" : "no") : undefined;
  };
  const [sources, { refetch: refetchSources }] = createResource(
    () => reads("quality:ViewSources"),
    (r) => (r === "yes" ? sourcesOrNone() : Promise.resolve([])),
  );
  const [catalogMissing, setCatalogMissing] = createSignal(false);
  const [asked] = createResource(
    () => {
      const r = reads("quality:ViewRules");
      return r && { r, n: mappings() };
    },
    (k) => (k.r === "yes" ? datasetsOrNone(setCatalogMissing) : Promise.resolve([])),
  );
  // The last answer while it is asked again (a table mapped): the tree stays.
  const datasets = () => asked.latest;
  return { sources, refetchSources, catalogMissing, datasets, datasetsError: () => asked.error };
}

/** The dialogs and menus the tree's rows open, mounted once. */
const ExplorerHosts: Component = () => (
  <>
    <ColumnHistoryHost />
    <ConsoleHost />
    <DeleteHost />
    <RuleDeleteHost />
    <TreeMenuHost />
    <MapTablesHost />
    <SourceActionsHost />
    <FilesHost />
  </>
);

/**
 * The explorer (decisions 0043 and 0049), the quality panel in the
 * sidebar: the lake, holding every server browsed as a database client
 * shows it, down to each table; a table a dataset reads is that dataset,
 * with its fields and the rules that read them, its runs and schedules in
 * its menu; and the lake's own tables and datasets apart. Kept as the
 * pages change.
 */
export const Explorer: Component = () => {
  const [who] = createResource(me);
  const { sources, refetchSources, catalogMissing, datasets, datasetsError } = explorerLists(who);
  const [query, setQuery] = createSignal("");
  const [mapping, setMapping] = createSignal<{ source: string; table: string }>();
  const [leftovers, setLeftovers] = createSignal(false);
  // The layers buckets' leftovers: the administrators' (decision 0114).
  const lakeMenu = () =>
    who()?.is_admin
      ? [{ label: t("quality:leftovers.action"), run: () => setLeftovers(true) }]
      : [];
  const manages = () => may(who(), "quality:ManageSources");
  const pipelines = () => may(who(), "quality:ViewPipelines");
  // Asked only of whoever may write their credentials.
  const [declared, { refetch: refetchDeclared }] = createResource(
    () => manages() || undefined,
    declaredOrNone,
  );
  // A saved source's listing says which engine it reaches a moment later.
  let following: (() => void) | undefined;
  onCleanup(() => following?.());
  const changed = () => {
    void refetchSources();
    void refetchDeclared();
    following?.();
    following = followEngine(refetchSources);
  };

  return (
    <div class="qd-explorer">
      <ExplorerHosts />
      <NewSource
        manages={manages()}
        campaigns={may(who(), "quality:ViewRules")}
        editsCampaigns={may(who(), "quality:EditRules")}
        onSaved={changed}
      />
      <input
        class="qd-explorer__filter"
        type="search"
        autocomplete="off"
        placeholder={t("quality:explorer.filter")}
        aria-label={t("quality:explorer.filter")}
        value={query()}
        onInput={(e) => setQuery(e.currentTarget.value)}
      />
      <LoadFailed when={sources.error || datasetsError()} />
      <Show when={catalogMissing()}>
        <NoCatalog />
      </Show>
      <Show when={sources() && datasets()}>
        <ul
          class="qd-tree"
          role="tree"
          aria-label={t("quality:explorer.title")}
          onPointerOver={(e) => titleIfCut(e.target)}
          onFocusIn={(e) => titleIfCut(e.target)}
        >
          <Branch
            id="lake"
            class="qd-tree-source qd-tree-lake"
            open
            onMenu={(e) => openMenu(e, lakeMenu())}
            menuButton={lakeMenu().length > 0}
            label={
              <span>
                <span class="qd-tree-icon">
                  <LakeIcon size={14} />
                </span>
                {t("quality:explorer.lake")}
              </span>
            }
          >
            {() => (
              <InLake
                sources={sources() ?? []}
                declared={declared() ?? []}
                datasets={datasets()!}
                query={query()}
                manages={manages()}
                lands={may(who(), "quality:LandFiles")}
                pipelines={pipelines()}
                maps={may(who(), "quality:ManageDatasets")}
                onMap={(source, table) => setMapping({ source, table })}
                onChanged={changed}
              />
            )}
          </Branch>
        </ul>
      </Show>
      <Show when={leftovers()}>
        <LeftoversDialog onClose={() => setLeftovers(false)} />
      </Show>
      <Show when={mapping()}>
        {(m) => (
          <MapDialog source={m().source} table={m().table} onClose={() => setMapping(undefined)} />
        )}
      </Show>
    </div>
  );
};
