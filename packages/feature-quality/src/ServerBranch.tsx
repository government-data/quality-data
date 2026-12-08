import { createResource, createSignal, For, onCleanup, Show, type Component } from "solid-js";
import { sourcesApi, type DatasetOut, type SourceView } from "./api";
import { databaseOf, inDatabase, otherDatabases, sourceSchemas, withDatasets } from "./explorer";
import { Branch } from "./Branch";
import { openMenu } from "./TreeMenu";
import { listings, listingsChanged } from "./explorerCache";
import { datasetShown, InDatabase, keptBy, Schemas } from "./ExplorerSchemas";
import { ListingStatus } from "./ListingStatus";
import { ServerIcon, SourcesNavIcon } from "./NavIcon";
import { sourceMenu } from "./SourceActions";
import { t } from "./i18n";
import { LoadFailed } from "./Notify";
import { onItsWay } from "./sources";

/** How often a listing on its way is asked again. */
const POLL_MS = 2000;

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
  pipelines: boolean;
  onMap: (table: string) => void;
  onChanged: () => void;
}> = (props) => {
  const [refused, setRefused] = createSignal(false);
  const again = async () => {
    setRefused(false);
    try {
      await sourcesApi.listTables(props.source.name);
      listingsChanged();
    } catch {
      setRefused(true);
    }
  };
  const mine = () => props.datasets.filter((d) => d.from?.source === props.source.name);
  const database = databaseOf(props.source.fields);
  return (
    <Branch
      id={props.source.name}
      class="qd-tree-source"
      open={!!props.query.trim() && mine().some((d) => datasetShown(d, props.query))}
      onMenu={(e) =>
        openMenu(
          e,
          sourceMenu(props.source, props.manages, () => void again(), props.onChanged),
        )
      }
      menuButton={props.manages}
      label={
        <span>
          <span class="qd-tree-icon">
            <ServerIcon size={14} />
          </span>
          <ServerName host={props.source.fields.host} source={props.source.name} />
        </span>
      }
    >
      {() => {
        const [listing, { refetch }] = createResource(listings, () =>
          sourcesApi.tables(props.source.name),
        );
        const timer = setInterval(() => onItsWay(listing()) && void refetch(), POLL_MS);
        onCleanup(() => clearInterval(timer));
        // Its server's other databases (decision 0108), asked as its listings are.
        const [found] = createResource(listings, () =>
          sourcesApi.databases(props.source.name).catch(() => []),
        );
        const others = () =>
          otherDatabases(props.source.name, database, found() ?? [], props.datasets);
        const own = () => inDatabase(props.datasets, props.source.name, database);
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
            onMap={(table) => props.onMap(database ? `${database}.${table}` : table)}
          />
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
            <InDatabase id={props.source.name} database={database}>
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
  onMap: (table: string) => void;
}> = (props) => (
  <Branch
    id={`${props.source}/+db/${props.database}`}
    class="qd-tree-schema"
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
      const [refused, setRefused] = createSignal(false);
      const ask = async () => {
        setRefused(false);
        try {
          await sourcesApi.listTables(props.source, props.database);
          listingsChanged();
        } catch {
          setRefused(true);
        }
      };
      const [listing, { refetch }] = createResource(listings, () =>
        sourcesApi.tables(props.source, props.database),
      );
      // Opened for the first time: listed now.
      if (!props.opened) void ask();
      const timer = setInterval(() => onItsWay(listing()) && void refetch(), POLL_MS);
      onCleanup(() => clearInterval(timer));
      const mine = () => inDatabase(props.datasets, props.source, props.own, props.database);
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
            onMap={(table) => props.onMap(`${props.database}.${table}`)}
          />
        </>
      );
    }}
  </Branch>
);

/**
 * A server's name in the tree (decision 0108): its host once an
 * administrator wrote it, the source's name beside it; the source's name
 * alone before.
 */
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
