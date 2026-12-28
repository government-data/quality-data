import { createResource, createSignal, For, onCleanup, Show, type Component } from "solid-js";
import { useNavigate } from "@solidjs/router";
import { sourcesApi, type DatasetOut, type SourceView } from "./api";
import { databaseOf, inDatabase, otherDatabases, sourceSchemas, withDatasets } from "./explorer";
import { Branch } from "./Branch";
import { openMenu } from "./TreeMenu";
import { listings, listingsChanged } from "./explorerCache";
import { datasetShown, InDatabase, keptBy, Schemas } from "./ExplorerSchemas";
import { ListingStatus } from "./ListingStatus";
import { SameEngineMark, SameEngineNote } from "./SameEngine";
import { ServerIcon, SourcesNavIcon } from "./NavIcon";
import { loadOpenMaps } from "./mapOpen";
import { sourceMenu } from "./SourceActions";
import { mapTablesMenu } from "./MapTablesDialog";
import { t } from "./i18n";
import { LoadFailed } from "./Notify";
import { onItsWay } from "./sources";
import { filesWithoutTables } from "./filesApi";
import { filesPagePath } from "./filesTabs";
import { loadsPagePath } from "./loadsApi";

/** How often a listing on its way is asked again. */
const POLL_MS = 2000;

/** Lists a source's database again (its own, or another of its server), and whether it was refused. */
function listsAgain(source: () => string, database: () => string | undefined = () => undefined) {
  const [refused, setRefused] = createSignal(false);
  const again = async () => {
    setRefused(false);
    try {
      await sourcesApi.listTables(source(), database());
      listingsChanged();
    } catch {
      setRefused(true);
    }
  };
  return [refused, again] as const;
}

/** A source's own menu items (its files too, for whoever lands them). */
const ownMenu = (
  p: { source: SourceView; manages: boolean; lands?: boolean; onChanged: () => void },
  again: () => Promise<void>,
  openPage: () => void,
  openLoads: () => void,
) => sourceMenu(p.source, p.manages, () => void again(), p.onChanged, p.lands, openPage, openLoads);

/** _Map tables_ of a source's own database, or of one of its schemas, for whoever may map. */
const ownMaps = (
  p: {
    source: SourceView;
    datasets: DatasetOut[];
    maps: boolean;
    manages: boolean;
    lands?: boolean;
  },
  database: string | undefined,
  own: DatasetOut[],
  schema?: string,
  openPage?: () => void,
) =>
  // A files source's tables are mapped from its page, set by set.
  p.maps && p.source.driver === "files" && openPage
    ? [{ label: t("quality:mapTables.action"), run: openPage }]
    : p.maps
      ? mapTablesMenu({
          source: p.source.name,
          database,
          schema,
          datasets: own,
          every: p.datasets,
          files: p.source.driver === "files" ? { manages: p.manages, lands: !!p.lands } : undefined,
        })
      : [];

/**
 * A server of the lake (decision 0043): its listing, asked for when opened
 * and again while it is on its way; its database, schemas and tables, each
 * dataset in place of the table it reads. Its menu lists it again, edits or
 * deletes it.
 */
export const ServerBranch: Component<{
  source: SourceView;
  datasets: DatasetOut[];
  query: string;
  manages: boolean;
  /** May land files (`quality:LandFiles`): a files source's menu offers its files. */
  lands?: boolean;
  pipelines: boolean;
  /** May map a table (`quality:ManageDatasets`): its databases and schemas offer _Map tables_. */
  maps: boolean;
  onMap: (table: string) => void;
  onChanged: () => void;
}> = (props) => {
  const [refused, again] = listsAgain(() => props.source.name);
  const navigate = useNavigate();
  const openPage = () => navigate(filesPagePath(props.source.name));
  const openLoads = () => navigate(loadsPagePath(props.source.name));
  const mine = () => props.datasets.filter((d) => d.from?.source === props.source.name);
  const database = databaseOf(props.source.fields);
  const own = () => inDatabase(props.datasets, props.source.name, database);
  /** _Map tables_ of its own database, or of one of its schemas. */
  const mapsIn = (schema?: string) => ownMaps(props, database, own(), schema, openPage);
  return (
    <Branch
      id={props.source.name}
      class="qd-tree-source"
      open={!!props.query.trim() && mine().some((d) => datasetShown(d, props.query))}
      onMenu={(e) =>
        openMenu(e, [
          // A source with no database level: its tables are mapped from here.
          ...(database ? [] : mapsIn()),
          ...ownMenu(props, again, openPage, openLoads),
        ])
      }
      menuButton
      label={<SourceLabel source={props.source} />}
    >
      {() => {
        const [listing, { refetch }] = createResource(listings, () =>
          sourcesApi.tables(props.source.name),
        );
        const timer = setInterval(() => onItsWay(listing()) && void refetch(), POLL_MS);
        onCleanup(() => clearInterval(timer));
        // Its tables' maps still open (decision 0111), asked as its listings are.
        createResource(listings, () => loadOpenMaps(props.source.name));
        // Its server's other databases (decision 0108), asked as its listings are.
        const [found] = createResource(listings, () =>
          sourcesApi.databases(props.source.name).catch(() => []),
        );
        const others = () =>
          otherDatabases(props.source.name, database, found() ?? [], props.datasets);
        const schemas = () =>
          withDatasets(
            listing() ? sourceSchemas(props.source.name, listing()!, own()) : [],
            props.source.name,
            own(),
          );
        const tree = () => (
          <Schemas
            schemas={schemas()}
            shown={keptBy(schemas(), props.query)}
            source={props.source.name}
            datasets={props.datasets}
            query={props.query}
            pipelines={props.pipelines}
            mapsIn={mapsIn}
            onMap={(table) => props.onMap(database ? `${database}.${table}` : table)}
          />
        );
        return (
          <>
            <li class="qd-tree-note">
              <LoadFailed when={listing.error} />
              <Show when={listing()}>{(l) => <ListingStatus listing={l()} />}</Show>
              <SameEngineNote source={props.source} />
              <Show when={refused()}>
                <p class="qd-error">{t("quality:sources.tables.refused")}</p>
              </Show>
              <FilesTreeHint
                source={props.source}
                listing={listing()}
                manages={props.manages}
                openPage={openPage}
              />
            </li>
            <InDatabase id={props.source.name} database={database} menu={mapsIn()}>
              {tree}
            </InDatabase>
            <For each={others()}>
              {(db) => (
                <DatabaseBranch
                  source={props.source.name}
                  own={database}
                  database={db.name}
                  opened={db.opened}
                  datasets={props.datasets}
                  query={props.query}
                  pipelines={props.pipelines}
                  maps={props.maps}
                  onMap={props.onMap}
                />
              )}
            </For>
          </>
        );
      }}
    </Branch>
  );
};

/** A files source's tables are its series' confirmed layouts: with none yet, it says how. */
const FilesTreeHint: Component<{
  source: SourceView;
  listing: Parameters<typeof filesWithoutTables>[1];
  manages: boolean;
  openPage: () => void;
}> = (props) => (
  <Show when={filesWithoutTables(props.source.driver, props.listing)}>
    <p class="qd-hint">
      <Show when={props.manages} fallback={t("quality:files.treeEmptyAsk")}>
        {t("quality:files.treeEmpty")}{" "}
        <button type="button" class="fk-btn fk-btn--sm" onClick={() => props.openPage()}>
          {t("quality:flow.menu")}
        </button>
      </Show>
    </p>
  </Show>
);

/**
 * Another database of a source's server (decision 0108): its schemas and
 * tables from its own listing, each dataset in place of the table it reads;
 * one never opened says so, and opening it lists it (its catalog made).
 */
const DatabaseBranch: Component<{
  source: string;
  own?: string;
  database: string;
  opened: boolean;
  datasets: DatasetOut[];
  query: string;
  pipelines: boolean;
  maps: boolean;
  onMap: (table: string) => void;
}> = (props) => {
  const mine = () => inDatabase(props.datasets, props.source, props.own, props.database);
  /** _Map tables_ of this database, or of one of its schemas. */
  const mapsIn = (schema?: string) =>
    props.maps
      ? mapTablesMenu({
          source: props.source,
          database: props.database,
          other: props.database,
          schema,
          datasets: mine(),
          every: props.datasets,
        })
      : [];
  return (
    <Branch
      id={`${props.source}/+db/${props.database}`}
      class="qd-tree-schema"
      onMenu={(e) => openMenu(e, mapsIn())}
      menuButton={props.maps}
      label={
        <span>
          <span class="qd-tree-icon">
            <SourcesNavIcon size={14} />
          </span>
          <span class="qd-mono">{props.database}</span>
          <Show when={!props.opened}>
            <span class="qd-pill">{t("quality:sources.notListed")}</span>
          </Show>
        </span>
      }
    >
      {() => {
        const [refused, ask] = listsAgain(
          () => props.source,
          () => props.database,
        );
        const [listing, { refetch }] = createResource(listings, () =>
          sourcesApi.tables(props.source, props.database),
        );
        // Opened for the first time: listed now.
        if (!props.opened) void ask();
        const timer = setInterval(() => onItsWay(listing()) && void refetch(), POLL_MS);
        onCleanup(() => clearInterval(timer));
        const schemas = () =>
          withDatasets(
            listing() ? sourceSchemas(props.source, listing()!, mine()) : [],
            props.source,
            mine(),
          );
        return (
          <>
            <li class="qd-tree-note">
              <LoadFailed when={listing.error} />
              <Show when={listing()}>{(l) => <ListingStatus listing={l()} />}</Show>
              <Show when={refused()}>
                <p class="qd-error">{t("quality:sources.tables.refused")}</p>
              </Show>
            </li>
            <Schemas
              schemas={schemas()}
              shown={keptBy(schemas(), props.query)}
              source={props.source}
              database={props.database}
              datasets={props.datasets}
              query={props.query}
              pipelines={props.pipelines}
              mapsIn={mapsIn}
              onMap={(table) => props.onMap(`${props.database}.${table}`)}
            />
          </>
        );
      }}
    </Branch>
  );
};

/**
 * A server's name in the tree (decision 0108): its host once an
 * administrator wrote it, the source's name beside it; the source's name
 * alone before.
 */
/** A source's branch label: its server, its name, and a warning when it shares its engine. */
const SourceLabel: Component<{ source: SourceView }> = (props) => (
  <span>
    <span class="qd-tree-icon">
      <ServerIcon size={14} />
    </span>
    <ServerName host={props.source.fields.host} source={props.source.name} />{" "}
    <SameEngineMark source={props.source} compact />
  </span>
);

const ServerName: Component<{ host?: string; source: string }> = (props) => (
  <Show when={props.host} fallback={props.source}>
    {(host) => (
      <>
        {host()}
        <span class="qd-muted qd-tree-aside">{props.source}</span>
      </>
    )}
  </Show>
);
