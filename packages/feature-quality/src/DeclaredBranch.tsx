import { Show, type Component } from "solid-js";
import type { DatasetOut, DeclaredSource } from "./api";
import { databaseOf, withDatasets } from "./explorer";
import { Branch } from "./Branch";
import { openMenu } from "./TreeMenu";
import { InDatabase, keptBy, Schemas } from "./ExplorerSchemas";
import { ServerIcon } from "./NavIcon";
import { declaredMenu } from "./SourceActions";
import { t } from "./i18n";

/**
 * A source the configuration declares and no one has saved (sdk decision
 * 0025): marked without credentials, its menu writes them; under it, the
 * tables its datasets read (0108), not checked until it is listed.
 */
export const DeclaredBranch: Component<{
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
