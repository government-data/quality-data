import { For, Match, Show, Switch, type Component } from "solid-js";
import { originOf, type Layout } from "./filesApi";
import { t } from "./i18n";
import {
  addColumn,
  confirmed,
  fixedOf,
  FROM_KINDS,
  fromKind,
  fromOf,
  reducedYear,
  removeColumn,
  textColumn,
  trinoNames,
  withColumn,
  type Column,
  type FromKind,
} from "./layoutModel";
import { Steps } from "./LayoutSteps";
import { TypeCell } from "./LayoutTypes";

const num = (v: string): number | undefined => {
  const n = Number.parseInt(v, 10);
  return Number.isFinite(n) && n > 0 ? n : undefined;
};

/** A column's start and end (fixed width), 1-based, both included. */
export const Positions: Component<{ c: Column; onChange: (c: Column) => void }> = (props) => (
  <>
    <input
      type="number"
      min="1"
      size="4"
      aria-label={t("quality:files.layout.start")}
      value={props.c.start ?? ""}
      onChange={(e) => props.onChange({ ...props.c, start: num(e.currentTarget.value) })}
    />
    –
    <input
      type="number"
      min="1"
      size="4"
      aria-label={t("quality:files.layout.end")}
      value={props.c.end ?? ""}
      onChange={(e) => props.onChange({ ...props.c, end: num(e.currentTarget.value) })}
    />
  </>
);

/** Where a column's text comes from, and what that source takes. */
const From: Component<{ c: Column; earlier: string[]; onChange: (c: Column) => void }> = (
  props,
) => {
  const kind = () => fromKind(props.c);
  const from = () => props.c.from as Record<string, Record<string, string>> | undefined;
  const fileDate = () =>
    (props.c.from as { file_date?: { pattern: string; base_year?: number | null } } | undefined)
      ?.file_date;
  return (
    <Show
      when={kind() !== "header"}
      fallback={<small>{t("quality:files.layout.fromHeader")}</small>}
    >
      <select
        aria-label={t("quality:files.layout.from")}
        value={kind()}
        onChange={(e) =>
          props.onChange({
            ...props.c,
            from: fromOf(e.currentTarget.value as FromKind, props.earlier),
          })
        }
      >
        <For each={FROM_KINDS}>
          {(k) => <option value={k}>{t(`quality:files.layout.fromKinds.${k}`)}</option>}
        </For>
      </select>{" "}
      <Switch>
        <Match when={kind() === "column"}>
          <select
            aria-label={t("quality:files.column")}
            value={from()?.column?.name ?? ""}
            onChange={(e) =>
              props.onChange({ ...props.c, from: { column: { name: e.currentTarget.value } } })
            }
          >
            <For each={props.earlier}>{(n) => <option value={n}>{n}</option>}</For>
          </select>
        </Match>
        <Match when={kind() === "file_date"}>
          <input
            size="18"
            aria-label={t("quality:files.pattern")}
            title={t("quality:files.layout.namePatternHint")}
            value={fileDate()?.pattern ?? ""}
            onInput={(e) =>
              props.onChange({
                ...props.c,
                from: {
                  file_date: {
                    pattern: e.currentTarget.value,
                    base_year: fileDate()?.base_year ?? null,
                  },
                },
              })
            }
          />
          <Show when={reducedYear(fileDate()?.pattern ?? "")}>
            {" "}
            <input
              type="number"
              min="1000"
              max="9999"
              size="5"
              aria-label={t("quality:files.layout.baseYear")}
              title={t("quality:files.layout.baseYearHint")}
              placeholder={t("quality:files.layout.baseYear")}
              value={String(fileDate()?.base_year ?? "")}
              onChange={(e) => {
                const n = Number.parseInt(e.currentTarget.value, 10);
                props.onChange({
                  ...props.c,
                  from: {
                    file_date: {
                      pattern: fileDate()?.pattern ?? "",
                      base_year: Number.isFinite(n) ? n : null,
                    },
                  },
                });
              }}
            />
          </Show>
        </Match>
        <Match when={kind() === "constant"}>
          <input
            size="10"
            aria-label={t("quality:files.layout.value")}
            value={from()?.constant?.value ?? ""}
            onInput={(e) =>
              props.onChange({ ...props.c, from: { constant: { value: e.currentTarget.value } } })
            }
          />
        </Match>
      </Switch>
    </Show>
  );
};

/**
 * Each column of the table: its name (editable, its Trino name beside it),
 * a fixed-width field's positions, where its text comes from, its type and
 * its steps; columns made from others are added and removed here.
 */
export const LayoutColumns: Component<{ layout: Layout; onChange: (l: Layout) => void }> = (
  props,
) => {
  const fixed = () => !!fixedOf(props.layout);
  const cols = () => props.layout.columns;
  const names = () => trinoNames(cols().map((c) => c.name));
  const set = (i: number, c: Column) =>
    props.onChange(withColumn(props.layout, i, () => ({ ...c, type: confirmed(c.type.value) })));
  const add = () => {
    const n = cols().length + 1;
    const c = fixed()
      ? { ...textColumn(`campo_${n}`), start: undefined }
      : textColumn(`col_${n}`, { constant: { value: "" } });
    props.onChange(addColumn(props.layout, c));
  };
  return (
    <div class="qd-scroll">
      <table class="qd-table">
        <thead>
          <tr>
            <th>{t("quality:files.column")}</th>
            <th>{t("quality:files.trinoName")}</th>
            <Show when={fixed()}>
              <th>{t("quality:files.layout.positions")}</th>
            </Show>
            <th>{t("quality:files.layout.from")}</th>
            <th>{t("quality:files.type")}</th>
            <th>{t("quality:files.layout.steps")}</th>
            <th />
          </tr>
        </thead>
        <tbody>
          <For each={cols()}>
            {(c, i) => {
              const earlier = () =>
                cols()
                  .slice(0, i())
                  .map((x) => x.name);
              return (
                <tr>
                  <td>
                    <input
                      size="14"
                      aria-label={t("quality:files.column")}
                      value={c.name}
                      onChange={(e) => set(i(), { ...c, name: e.currentTarget.value.trim() })}
                    />
                  </td>
                  <td class="qd-mono">{names()[i()]}</td>
                  <Show when={fixed()}>
                    <td>
                      <Show when={fromKind(c) === "field"} fallback="—">
                        <Positions c={c} onChange={(n) => set(i(), n)} />
                      </Show>
                    </td>
                  </Show>
                  <td>
                    <From c={c} earlier={earlier()} onChange={(n) => set(i(), n)} />
                  </td>
                  <td>
                    <TypeCell
                      ty={c.type.value}
                      onChange={(ty) => set(i(), { ...c, type: confirmed(ty) })}
                    />{" "}
                    <small class={originOf(c.type).origin === "detected" ? "qd-pill" : "qd-hint"}>
                      {originOf(c.type).origin === "detected"
                        ? t("quality:files.detected", { n: originOf(c.type).n })
                        : t("quality:files.confirmed")}
                    </small>
                  </td>
                  <td>
                    <Steps
                      steps={c.steps ?? []}
                      earlier={earlier()}
                      onChange={(steps) => set(i(), { ...c, steps })}
                    />
                  </td>
                  <td>
                    <button
                      type="button"
                      class="fk-btn fk-btn--ghost"
                      aria-label={t("quality:files.layout.removeColumn")}
                      disabled={cols().length < 2}
                      onClick={() => props.onChange(removeColumn(props.layout, i()))}
                    >
                      ×
                    </button>
                  </td>
                </tr>
              );
            }}
          </For>
        </tbody>
      </table>
      <button type="button" class="fk-btn" onClick={add}>
        {t("quality:files.layout.addColumn")}
      </button>
    </div>
  );
};
