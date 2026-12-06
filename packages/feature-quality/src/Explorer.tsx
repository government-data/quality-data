import "./quality.css";
import {
  createResource,
  createSignal,
  For,
  onCleanup,
  Show,
  type Component,
  type JSX,
} from "solid-js";
import { may, me, sourcesApi, type DatasetOut, type DeclaredSource, type SourceView } from "./api";
import {
  databaseOf,
  filterSchemas,
  inDatabase,
  otherDatabases,
  fromUnseen,
  lakeOnly,
  matches,
  readsWhat,
  sourceSchemas,
  withDatasets,
  type SchemaNode,
  type TableNode,
} from "./explorer";
import { Branch } from "./Branch";
import { ColumnHistoryHost } from "./ColumnHistory";
import { ConsoleHost, schemaMenu } from "./Console";
import { deleteMenu, DeleteHost } from "./DeleteDialog";
import { RuleDeleteHost } from "./RuleDelete";
import { openMenu, TreeMenuHost } from "./TreeMenu";
import { RunHost } from "./RunDialog";
import { listings, listingsChanged, mappings } from "./explorerCache";
import { DatasetBranch, LakeDatasets } from "./DatasetBranch";
import { ExplorerTable } from "./ExplorerTable";
import { ListingStatus } from "./ListingStatus";
import { MapDialog } from "./MapDialog";
import { LakeIcon, ServerIcon, SourcesNavIcon } from "./NavIcon";
import { declaredMenu, NewSource, SourceActionsHost, sourceMenu } from "./SourceActions";
import { t } from "./i18n";
import { LoadFailed, NoCatalog } from "./Notify";
import { datasetsOrNone, declaredOrNone, sourcesOrNone } from "./explorerLoad";
import { onItsWay } from "./sources";

/** How often a listing on its way is asked again. */
const POLL_MS = 2000;

/** Whether a dataset is kept by the filter: by its name, what it reads or a field. */
const datasetShown = (d: DatasetOut, query: string) =>
  !query.trim() || matches(query, d.name, readsWhat(d), ...d.fields.map((f) => f.field));

/**
 * A database's schemas, each with its tables; a table a dataset reads is
 * that dataset's node, in its place (one per dataset that reads it); those
 * the filter leaves out hidden.
 */
const Schemas: Component<{
  schemas: SchemaNode[];
  /** The schemas and `schema.table`s the filter keeps by their names. */
  shown: Set<string>;
  source?: string;
  /** Another database of the source's server (decision 0108); none: its own. */
  database?: string;
  datasets: DatasetOut[];
  query: string;
  pipelines: boolean;
  onMap?: (table: string) => void;
}> = (props) => {
  const byName = (name: string) => props.datasets.find((d) => d.name === name);
  // A source's table no dataset reads shows only when the filter asks for
  // it (to map it); the tree is the datasets'.
  const tableShown = (schema: string, table: TableNode) =>
    (props.shown.has(`${schema}.${table.name}`) &&
      (!props.source || table.datasets.length > 0 || !!props.query.trim())) ||
    table.datasets.some((n) => {
      const d = byName(n);
      return !!d && !!props.query.trim() && datasetShown(d, props.query);
    });
  return (
    <For each={props.schemas}>
      {(schema) => (
        <Branch
          id={`${props.source ?? ""}/${schema.name}`}
          hidden={!schema.tables.some((t) => tableShown(schema.name, t))}
          class="qd-tree-schema"
          open={!!props.query.trim()}
          onMenu={(e) =>
            !props.source &&
            openMenu(e, [
              ...schemaMenu(schema.name, schema.tables),
              ...deleteMenu({ namespace: schema.name, tables: schema.tables.length }),
            ])
          }
          label={<span class="qd-mono">{schema.name || "—"}</span>}
        >
          {() => (
            <For each={schema.tables}>
              {(table) => (
                <Show
                  when={table.datasets.length && props.source}
                  fallback={
                    <ExplorerTable
                      table={table}
                      source={props.source}
                      database={props.database}
                      hidden={!tableShown(schema.name, table)}
                      datasets={props.datasets}
                      onMap={props.onMap}
                    />
                  }
                >
                  <For each={table.datasets}>
                    {(name) => (
                      <Show when={byName(name)}>
                        {(d) => (
                          <Show
                            when={datasetShown(d(), props.query) || tableShown(schema.name, table)}
                          >
                            <DatasetBranch dataset={d()} pipelines={props.pipelines} inPlace />
                          </Show>
                        )}
                      </Show>
                    )}
                  </For>
                </Show>
              )}
            </For>
          )}
        </Branch>
      )}
    </For>
  );
};

/** The tables a listing has, kept by the filter, as `schema` and `schema.table`. */
const keptBy = (schemas: SchemaNode[], query: string) =>
  new Set(
    filterSchemas(schemas, query).flatMap((s) => [
      s.name,
      ...s.tables.map((t) => `${s.name}.${t.name}`),
    ]),
  );

/**
 * A server of the lake (decision 0043): its listing, asked for when opened
 * and again while it is on its way; its database, schemas and tables, each
 * dataset in place of the table it reads. Its menu lists it again, edits or
 * deletes it.
 */
const ServerBranch: Component<{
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

/** The level of a source's database, between its server and its schemas, when it reads one. */
const InDatabase: Component<{ id: string; database?: string; children: () => JSX.Element }> = (
  props,
) => (
  <Show when={props.database} fallback={props.children()}>
    {(db) => (
      <Branch
        id={`${props.id}/+database`}
        class="qd-tree-schema"
        open
        label={
          <span>
            <span class="qd-tree-icon">
              <SourcesNavIcon size={14} />
            </span>
            <span class="qd-mono">{db()}</span>
          </span>
        }
      >
        {props.children}
      </Branch>
    )}
  </Show>
);

/**
 * A source the configuration declares and no one has saved (sdk decision
 * 0025): marked without credentials, its menu writes them; under it, the
 * tables its datasets read (0108), not checked until it is listed.
 */
const DeclaredBranch: Component<{
  source: DeclaredSource;
  datasets: DatasetOut[];
  query: string;
  pipelines: boolean;
  onChanged: () => void;
}> = (props) => {
  const schemas = () => withDatasets([], props.source.name, props.datasets);
  const database = () =>
    databaseOf(props.source.fields) ??
    props.datasets.find((d) => d.from?.source === props.source.name && d.from.database)?.from
      ?.database ??
    undefined;
  return (
    <Branch
      id={`declared/${props.source.name}`}
      class="qd-tree-source qd-tree-declared"
      onMenu={(e) => openMenu(e, declaredMenu(props.source, props.onChanged))}
      menuButton
      label={
        <span>
          <span class="qd-tree-icon">
            <ServerIcon size={14} />
          </span>
          {props.source.name}
          <span class="qd-pill">{t("quality:sources.declared")}</span>
        </span>
      }
    >
      {() => (
        <>
          <li class="qd-tree-note">
            <p class="qd-muted">
              {t("quality:sources.declaredNote", { version: props.source.version })}
            </p>
            <Show when={schemas().length}>
              <p class="qd-muted">{t("quality:sources.unverified")}</p>
            </Show>
          </li>
          <InDatabase id={`declared/${props.source.name}`} database={database()}>
            {() => (
              <Schemas
                schemas={schemas()}
                shown={keptBy(schemas(), props.query)}
                source={props.source.name}
                datasets={props.datasets}
                query={props.query}
                pipelines={props.pipelines}
              />
            )}
          </InDatabase>
        </>
      )}
    </Branch>
  );
};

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
  pipelines: boolean;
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
          pipelines={props.pipelines}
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
 * The explorer (decisions 0043 and 0049), the quality panel in the
 * sidebar: the lake, holding every server browsed as a database client
 * shows it, down to each table; a table a dataset reads is that dataset,
 * with its fields and the rules that read them, its runs and schedules in
 * its menu; and the lake's own tables and datasets apart. Kept as the
 * pages change.
 */
export const Explorer: Component = () => {
  const [sources, { refetch: refetchSources }] = createResource(sourcesOrNone);
  const [catalogMissing, setCatalogMissing] = createSignal(false);
  const [asked] = createResource(mappings, () => datasetsOrNone(setCatalogMissing));
  // The last answer while it is asked again (a table mapped): the tree stays.
  const datasets = () => asked.latest;
  const [who] = createResource(me);
  const [query, setQuery] = createSignal("");
  const [mapping, setMapping] = createSignal<{ source: string; table: string }>();
  const manages = () => may(who(), "quality:ManageSources");
  const pipelines = () => may(who(), "quality:ViewPipelines");
  // Asked only of whoever may write their credentials.
  const [declared, { refetch: refetchDeclared }] = createResource(
    () => manages() || undefined,
    declaredOrNone,
  );
  const changed = () => {
    void refetchSources();
    void refetchDeclared();
  };

  return (
    <div class="qd-explorer">
      <ColumnHistoryHost />
      <ConsoleHost />
      <DeleteHost />
      <RuleDeleteHost />
      <TreeMenuHost />
      <RunHost />
      <SourceActionsHost />
      <NewSource
        manages={manages()}
        campaigns={may(who(), "quality:ViewRules")}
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
      <LoadFailed when={sources.error || asked.error} />
      <Show when={catalogMissing()}>
        <NoCatalog />
      </Show>
      <Show when={sources() && datasets()}>
        <ul class="qd-tree" role="tree" aria-label={t("quality:explorer.title")}>
          <Branch
            id="lake"
            class="qd-tree-source qd-tree-lake"
            open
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
                pipelines={pipelines()}
                onMap={(source, table) => setMapping({ source, table })}
                onChanged={changed}
              />
            )}
          </Branch>
        </ul>
      </Show>
      <Show when={mapping()}>
        {(m) => (
          <MapDialog source={m().source} table={m().table} onClose={() => setMapping(undefined)} />
        )}
      </Show>
    </div>
  );
};
