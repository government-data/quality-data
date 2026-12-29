import { encodingKey, standardEncoding } from "./standardNames";
import { For, Match, Show, Switch, type Component } from "solid-js";
import { ENCODINGS, withEncoding, type Layout } from "./filesApi";
import { t } from "./i18n";
import {
  confirmed,
  CONTROL_KINDS,
  COUNT_OF,
  controlsOf,
  fixedOf,
  metadataFields,
  metadataLabel,
  textColumn,
  withControls,
  withFixed,
  type Column,
  type Control,
  type ControlKind,
  type CountOf,
  type FixedRecord,
  type LineEnd,
  type Role,
  type When,
} from "./layoutModel";
import { Positions } from "./LayoutColumns";
import { Steps } from "./LayoutSteps";
import { TypeCell } from "./LayoutTypes";

const ROLES: Role[] = ["header", "trailer", "detail", "skip"];
const LINE_ENDS: LineEnd[] = ["any", "crlf", "lf"];

const num = (v: string, d: number) => {
  const n = Number.parseInt(v, 10);
  return Number.isFinite(n) && n > 0 ? n : d;
};

/** How a record type's lines are told: any line, first, last, or a slice's value. */
const WhenCell: Component<{ when?: When; onChange: (w?: When) => void }> = (props) => {
  const kind = () => (!props.when ? "any" : "line" in props.when ? props.when.line : "slice");
  const slice = () =>
    props.when && "slice" in props.when ? props.when.slice : { start: 1, end: 1, equals: "" };
  return (
    <>
      <select
        aria-label={t("quality:files.layout.when")}
        value={kind()}
        onChange={(e) => {
          const v = e.currentTarget.value;
          props.onChange(
            v === "any"
              ? undefined
              : v === "slice"
                ? { slice: slice() }
                : { line: v as "first" | "last" },
          );
        }}
      >
        <For each={["any", "first", "last", "slice"]}>
          {(k) => <option value={k}>{t(`quality:files.layout.whenKinds.${k}`)}</option>}
        </For>
      </select>
      <Show when={kind() === "slice"}>
        {" "}
        <input
          type="number"
          size="3"
          aria-label={t("quality:files.layout.start")}
          value={slice().start}
          onChange={(e) =>
            props.onChange({ slice: { ...slice(), start: num(e.currentTarget.value, 1) } })
          }
        />
        –
        <input
          type="number"
          size="3"
          aria-label={t("quality:files.layout.end")}
          value={slice().end}
          onChange={(e) =>
            props.onChange({ slice: { ...slice(), end: num(e.currentTarget.value, 1) } })
          }
        />{" "}
        =
        <input
          size="4"
          aria-label={t("quality:files.layout.equals")}
          value={slice().equals}
          onInput={(e) => props.onChange({ slice: { ...slice(), equals: e.currentTarget.value } })}
        />
      </Show>
    </>
  );
};

/** A header's or trailer's fields: name, positions, type and steps each. */
const RecordFields: Component<{ fields: Column[]; onChange: (f: Column[]) => void }> = (props) => {
  const set = (i: number, c: Column) =>
    props.onChange(props.fields.map((x, j) => (j === i ? c : x)));
  return (
    <div class="qd-record-fields">
      <For each={props.fields}>
        {(f, i) => (
          <div class="qd-files-row">
            <input
              size="12"
              aria-label={t("quality:files.layout.fieldName")}
              value={f.name}
              onChange={(e) => set(i(), { ...f, name: e.currentTarget.value.trim() })}
            />{" "}
            <Positions c={f} onChange={(c) => set(i(), c)} />{" "}
            <TypeCell
              ty={f.type.value}
              onChange={(ty) => set(i(), { ...f, type: confirmed(ty) })}
            />{" "}
            <Steps
              steps={f.steps ?? []}
              earlier={props.fields.slice(0, i()).map((x) => x.name)}
              onChange={(steps) => set(i(), { ...f, steps })}
            />{" "}
            <button
              type="button"
              class="fk-btn fk-btn--ghost"
              aria-label={t("quality:files.layout.removeField")}
              onClick={() => props.onChange(props.fields.filter((_, j) => j !== i()))}
            >
              ×
            </button>
          </div>
        )}
      </For>
      <button
        type="button"
        class="fk-btn fk-btn--ghost"
        onClick={() =>
          props.onChange([...props.fields, textColumn(`campo_${props.fields.length + 1}`)])
        }
      >
        {t("quality:files.layout.addField")}
      </button>
    </div>
  );
};

/** The record types: name, role, how its lines are told, width, and a header's fields. */
const Records: Component<{ layout: Layout; onChange: (l: Layout) => void }> = (props) => {
  const records = () => fixedOf(props.layout)?.records ?? [];
  const put = (rs: FixedRecord[]) =>
    props.onChange(withFixed(props.layout, (f) => ({ ...f, records: rs })));
  const set = (i: number, r: FixedRecord) => put(records().map((x, j) => (j === i ? r : x)));
  return (
    <fieldset class="qd-fieldset">
      <legend>{t("quality:files.layout.records")}</legend>
      <p class="qd-hint">{t("quality:files.layout.recordsHint")}</p>
      <For each={records()}>
        {(r, i) => (
          <div class="qd-record">
            <div class="qd-files-row">
              <input
                size="12"
                aria-label={t("quality:files.layout.recordName")}
                value={r.name}
                onChange={(e) => set(i(), { ...r, name: e.currentTarget.value.trim() })}
              />{" "}
              <select
                aria-label={t("quality:files.layout.role")}
                value={r.role}
                onChange={(e) => set(i(), { ...r, role: e.currentTarget.value as Role })}
              >
                <For each={ROLES}>
                  {(k) => <option value={k}>{t(`quality:files.layout.roles.${k}`)}</option>}
                </For>
              </select>{" "}
              <WhenCell when={r.when} onChange={(when) => set(i(), { ...r, when })} />{" "}
              <label class="qd-inline">
                {t("quality:files.layout.width")}{" "}
                <input
                  type="number"
                  min="1"
                  size="4"
                  value={r.width ?? ""}
                  onChange={(e) =>
                    set(i(), { ...r, width: num(e.currentTarget.value, 0) || undefined })
                  }
                />
              </label>{" "}
              <button
                type="button"
                class="fk-btn fk-btn--ghost"
                aria-label={t("quality:files.layout.removeRecord")}
                onClick={() => put(records().filter((_, j) => j !== i()))}
              >
                ×
              </button>
            </div>
            <Show when={r.role === "header" || r.role === "trailer"}>
              <RecordFields
                fields={r.fields ?? []}
                onChange={(fields) => set(i(), { ...r, fields })}
              />
            </Show>
          </div>
        )}
      </For>
      <button
        type="button"
        class="fk-btn"
        onClick={() =>
          put([...records(), { name: `registro_${records().length + 1}`, role: "detail" }])
        }
      >
        {t("quality:files.layout.addRecord")}
      </button>
    </fieldset>
  );
};

/** What a count control counts: the detail records or every line. */
const CountOfSelect: Component<{ c: Control; onChange: (c: Control) => void }> = (props) => (
  <select
    aria-label={t("quality:files.layout.countOfLabel")}
    value={props.c.of ?? "detail"}
    onChange={(e) => {
      const of = e.currentTarget.value as CountOf;
      const rest: Control = { ...props.c };
      delete rest.of;
      props.onChange(of === "detail" ? rest : { ...rest, of });
    }}
  >
    <For each={COUNT_OF}>
      {(k) => <option value={k}>{t(`quality:files.layout.countOf.${k}`)}</option>}
    </For>
  </select>
);

/** The control totals: each a count, sum, distinct count or sequence against a header field. */
const Controls: Component<{ layout: Layout; onChange: (l: Layout) => void }> = (props) => {
  const list = () => controlsOf(props.layout);
  const meta = () => metadataFields(props.layout);
  const cols = () => props.layout.columns.map((c) => c.name);
  const put = (cs: Control[]) => props.onChange(withControls(props.layout, cs));
  const set = (i: number, c: Control) => put(list().map((x, j) => (j === i ? c : x)));
  return (
    <fieldset class="qd-fieldset">
      <legend>{t("quality:files.layout.controls")}</legend>
      <p class="qd-hint">{t("quality:files.layout.controlsHint")}</p>
      <For each={list()}>
        {(c, i) => (
          <div class="qd-files-row">
            <input
              size="12"
              aria-label={t("quality:files.layout.controlName")}
              value={c.name}
              onChange={(e) => set(i(), { ...c, name: e.currentTarget.value.trim() })}
            />{" "}
            <select
              aria-label={t("quality:files.layout.controlKind")}
              value={c.kind}
              onChange={(e) => {
                const kind = e.currentTarget.value as ControlKind;
                const base: Control = { name: c.name, field: c.field ?? null, kind };
                set(
                  i(),
                  kind === "count" ? base : { ...base, column: c.column ?? cols()[0] ?? "" },
                );
              }}
            >
              <For each={CONTROL_KINDS}>
                {(k) => <option value={k}>{t(`quality:files.layout.controlKinds.${k}`)}</option>}
              </For>
            </select>{" "}
            <Switch>
              <Match when={c.kind === "count"}>
                <CountOfSelect c={c} onChange={(n) => set(i(), n)} />
              </Match>
              <Match when={c.kind !== "count"}>
                <select
                  aria-label={t("quality:files.column")}
                  value={c.column ?? ""}
                  onChange={(e) => set(i(), { ...c, column: e.currentTarget.value })}
                >
                  <For each={cols()}>{(n) => <option value={n}>{n}</option>}</For>
                </select>
              </Match>
            </Switch>{" "}
            {t("quality:files.layout.against")}{" "}
            <select
              aria-label={t("quality:files.layout.field")}
              value={c.field ?? ""}
              onChange={(e) => set(i(), { ...c, field: e.currentTarget.value || null })}
            >
              <option value="">—</option>
              {/* A control saved before fields were named by record names one alone. */}
              <Show when={c.field && !meta().includes(c.field)}>
                <option value={c.field ?? ""}>{c.field}</option>
              </Show>
              <For each={meta()}>{(n) => <option value={n}>{metadataLabel(n)}</option>}</For>
            </select>{" "}
            <button
              type="button"
              class="fk-btn fk-btn--ghost"
              aria-label={t("quality:files.layout.removeControl")}
              onClick={() => put(list().filter((_, j) => j !== i()))}
            >
              ×
            </button>
          </div>
        )}
      </For>
      <button
        type="button"
        class="fk-btn"
        disabled={meta().length === 0}
        onClick={() =>
          put([
            ...list(),
            { name: `control_${list().length + 1}`, kind: "count", field: meta()[0] ?? null },
          ])
        }
      >
        {t("quality:files.layout.addControl")}
      </button>
    </fieldset>
  );
};

/**
 * A fixed-width file's reading (decision 0114, amendment of 2026-12-27):
 * its encoding and line ends, its record types and the control totals.
 */
export const LayoutFixed: Component<{ layout: Layout; onChange: (l: Layout) => void }> = (
  props,
) => {
  const f = () => fixedOf(props.layout);
  return (
    <Show when={f()}>
      {(fw) => (
        <>
          <p class="qd-hint">{t("quality:files.layout.fixedHint")}</p>
          <div class="qd-files-row">
            <label>
              {t("quality:files.encoding")}{" "}
              <select
                value={standardEncoding(props.layout.encoding.value)}
                onChange={(e) => props.onChange(withEncoding(props.layout, e.currentTarget.value))}
              >
                <For each={ENCODINGS}>
                  {(c) => (
                    <option value={c}>{t(`quality:files.encodings.${encodingKey(c)}`)}</option>
                  )}
                </For>
              </select>
            </label>{" "}
            <label>
              {t("quality:files.layout.lineEnd")}{" "}
              <select
                value={fw().line_end.value}
                onChange={(e) =>
                  props.onChange(
                    withFixed(props.layout, (x) => ({
                      ...x,
                      line_end: confirmed(e.currentTarget.value as LineEnd),
                    })),
                  )
                }
              >
                <For each={LINE_ENDS}>
                  {(k) => <option value={k}>{t(`quality:files.layout.lineEnds.${k}`)}</option>}
                </For>
              </select>
            </label>
          </div>
          <Records layout={props.layout} onChange={props.onChange} />
          <Controls layout={props.layout} onChange={props.onChange} />
        </>
      )}
    </Show>
  );
};
