import { For, Show, type Component, type JSX } from "solid-js";
import { A } from "@solidjs/router";
import { type DatasetOut } from "./api";
import { propertiesPath } from "./explorer";
import { t } from "./i18n";
import { Prop, PropsTable } from "./PropsTable";
import { sides, type ReaderOut, type RelationOut, type Relations } from "./relationsApi";

/** A dataset's name, linked to its properties when the person may open them. */
const DatasetName: Component<{ name: string; datasets?: DatasetOut[] }> = (props) => {
  const from = () => props.datasets?.find((d) => d.name === props.name)?.from;
  return (
    <Show when={from()} fallback={props.name}>
      {(f) => (
        <A
          class="qd-link"
          href={propertiesPath({
            source: f().source,
            database: f().database ?? undefined,
            schema: f().schema ?? "",
            table: f().table,
          })}
        >
          {props.name}
        </A>
      )}
    </Show>
  );
};

/** The join in one line: this side's fields → the other table's key. */
const Join: Component<{ left: string; right: JSX.Element; derivable: boolean }> = (props) => (
  <span class="qd-join">
    <span class="qd-mono" classList={{ "qd-hint": !props.derivable }}>
      {props.left}
    </span>
    <span class="qd-join-arrow" role="img" aria-label={t("quality:relations.joinsTo")}>
      →
    </span>
    {props.right}
  </span>
);

/** What qualifies a join: its `where`, the rules that say it, or that none does. */
const Notes: Component<{ filter?: string | null; rules?: string[]; derivable: boolean }> = (
  props,
) => (
  <>
    <Show when={props.filter}>
      {(w) => (
        <small class="qd-hint qd-join-note">
          {t("quality:relations.where")} <span class="qd-mono">{w()}</span>
        </small>
      )}
    </Show>
    <Show
      when={props.derivable}
      fallback={<small class="qd-hint qd-join-note">{t("quality:relations.notDerivable")}</small>}
    >
      <Show when={props.rules?.length}>
        <small class="qd-hint qd-join-note">
          {t("quality:relations.rules", { rules: props.rules!.join(", ") })}
        </small>
      </Show>
    </Show>
  </>
);

/** One reference of the table's global rules. */
const ReferenceRow: Component<{
  dataset: string;
  r: RelationOut;
  owners?: string | null;
  datasets?: DatasetOut[];
}> = (props) => (
  <Prop name={props.r.name}>
    <Join
      left={sides(props.dataset, props.r.fields)}
      derivable={props.r.fields.length > 0}
      right={
        <span class="qd-mono">
          <DatasetName name={props.r.dataset} datasets={props.datasets} />.{props.r.key}
        </span>
      }
    />
    <Show when={!props.r.exists}>
      <small class="qd-hint qd-join-note">{t("quality:relations.missing")}</small>
    </Show>
    <Show when={props.owners === props.r.name}>
      <small class="qd-mark qd-join-note">{t("quality:relations.ownersLink")}</small>
    </Show>
    <Notes filter={props.r.where} rules={props.r.rules} derivable={props.r.fields.length > 0} />
  </Prop>
);

/** Another table's reference to this one. */
const ReaderRow: Component<{ dataset: string; r: ReaderOut; datasets?: DatasetOut[] }> = (
  props,
) => (
  <Prop
    name={props.r.dataset}
    label={<DatasetName name={props.r.dataset} datasets={props.datasets} />}
  >
    <Join
      left={sides(props.r.dataset, props.r.fields)}
      derivable={props.r.fields.length > 0}
      right={<span class="qd-mono">{`${props.dataset}.${props.r.key}`}</span>}
    />
    <small class="qd-hint qd-join-note">
      {t("quality:relations.reference")} <span class="qd-mono">{props.r.reference}</span>
    </small>
    <Notes filter={props.r.where} derivable={props.r.fields.length > 0} />
  </Prop>
);

/**
 * A table's relations: what its global rules reference (each join as
 * `this.field → other.key`, its `where`, the rules that say it, or that no
 * rule fixes the field) and the tables whose rules read it.
 */
export const RelationsPanel: Component<{
  dataset: string;
  relations: Relations;
  /** The reference the owners' link names, marked. */
  owners?: string | null;
  /** The datasets the person may open, for the links. */
  datasets?: DatasetOut[];
}> = (props) => (
  <div class="qd-relations">
    <Show when={props.relations.references.length}>
      <h3 class="qd-props-sub">{t("quality:relations.reads")}</h3>
      <PropsTable label={t("quality:relations.reads")}>
        <For each={props.relations.references}>
          {(r) => (
            <ReferenceRow
              dataset={props.dataset}
              r={r}
              owners={props.owners}
              datasets={props.datasets}
            />
          )}
        </For>
      </PropsTable>
    </Show>
    <Show when={props.relations.readers.length || props.relations.hidden_readers}>
      <h3 class="qd-props-sub">{t("quality:relations.readBy")}</h3>
      <Show when={props.relations.readers.length}>
        <PropsTable label={t("quality:relations.readBy")}>
          <For each={props.relations.readers}>
            {(r) => <ReaderRow dataset={props.dataset} r={r} datasets={props.datasets} />}
          </For>
        </PropsTable>
      </Show>
      <Show when={props.relations.hidden_readers}>
        <p class="qd-hint">
          {t("quality:relations.hidden", { count: props.relations.hidden_readers })}
        </p>
      </Show>
    </Show>
    <p class="qd-hint">{t("quality:relations.explain")}</p>
  </div>
);
