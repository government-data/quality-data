import { dateKey, standardDate } from "./standardNames";
import { For, Show, type Component } from "solid-js";
import { TYPE_KINDS, typeOf, type ColumnType, type TypeKind } from "./filesApi";
import { t } from "./i18n";
import { ALL_DATE_FORMATS, shortYear } from "./layoutModel";

type Decimal = ColumnType & { kind: "decimal" };
type DateType = ColumnType & { kind: "date" };

/** A decimal's options: its mark, its decimals, implied, trailing sign, rate ×100. */
const DecimalOptions: Component<{ ty: Decimal; onChange: (ty: ColumnType) => void }> = (props) => {
  const flag = (k: "implied" | "trailing_sign" | "percent", label: string) => (
    <label class="qd-inline">
      <input
        type="checkbox"
        checked={!!props.ty[k]}
        onChange={(e) => props.onChange({ ...props.ty, [k]: e.currentTarget.checked })}
      />{" "}
      {t(`quality:files.layout.${label}`)}
    </label>
  );
  return (
    <>
      <select
        aria-label={t("quality:files.point")}
        value={props.ty.point}
        onChange={(e) => props.onChange({ ...props.ty, point: e.currentTarget.value })}
      >
        <option value=",">{t("quality:files.comma")}</option>
        <option value=".">{t("quality:files.dot")}</option>
      </select>{" "}
      <label class="qd-inline">
        {t("quality:files.layout.scale")}{" "}
        <input
          type="number"
          min="0"
          max="18"
          size="2"
          value={props.ty.scale}
          onChange={(e) =>
            props.onChange({ ...props.ty, scale: Number(e.currentTarget.value) || 0 })
          }
        />
      </label>{" "}
      {flag("implied", "implied")} {flag("trailing_sign", "trailingSign")}{" "}
      {flag("percent", "percent")}
    </>
  );
};

/** A date's form, the other forms tried, and a two-digit year's pivot. */
const DateOptions: Component<{ ty: DateType; onChange: (ty: ColumnType) => void }> = (props) => {
  const also = () => props.ty.also ?? [];
  const needsPivot = () => [props.ty.format, ...also()].some(shortYear);
  const toggle = (f: string, on: boolean) =>
    props.onChange({
      ...props.ty,
      also: on ? [...also(), f] : also().filter((x) => standardDate(x) !== f),
    });
  return (
    <>
      <select
        aria-label={t("quality:files.dateFormat")}
        value={standardDate(props.ty.format)}
        onChange={(e) => props.onChange({ ...props.ty, format: e.currentTarget.value })}
      >
        <For each={ALL_DATE_FORMATS}>
          {(f) => <option value={f}>{t(`quality:files.dates.${dateKey(f)}`)}</option>}
        </For>
      </select>{" "}
      <details class="qd-inline">
        <summary>{t("quality:files.layout.alsoDates", { count: also().length })}</summary>
        <For each={ALL_DATE_FORMATS.filter((f) => f !== standardDate(props.ty.format))}>
          {(f) => (
            <label class="qd-block">
              <input
                type="checkbox"
                checked={also().some((x) => standardDate(x) === f)}
                onChange={(e) => toggle(f, e.currentTarget.checked)}
              />{" "}
              {t(`quality:files.dates.${dateKey(f)}`)}
            </label>
          )}
        </For>
      </details>
      <Show when={needsPivot()}>
        {" "}
        <label class="qd-inline" title={t("quality:files.layout.pivotHint")}>
          {t("quality:files.layout.pivot")}{" "}
          <input
            type="number"
            min="0"
            max="100"
            size="3"
            value={props.ty.pivot ?? ""}
            onChange={(e) => {
              const n = Number.parseInt(e.currentTarget.value, 10);
              props.onChange({ ...props.ty, pivot: Number.isFinite(n) ? n : null });
            }}
          />
        </label>
      </Show>
    </>
  );
};

/** A column's type: its kind and what that kind takes. */
export const TypeCell: Component<{ ty: ColumnType; onChange: (ty: ColumnType) => void }> = (
  props,
) => (
  <>
    <select
      aria-label={t("quality:files.type")}
      value={props.ty.kind}
      onChange={(e) => props.onChange(typeOf(e.currentTarget.value as TypeKind, props.ty))}
    >
      <For each={TYPE_KINDS}>
        {(k) => <option value={k}>{t(`quality:files.kinds.${k}`)}</option>}
      </For>
    </select>{" "}
    <Show when={props.ty.kind === "decimal"}>
      <DecimalOptions ty={props.ty as Decimal} onChange={props.onChange} />
    </Show>
    <Show when={props.ty.kind === "date"}>
      <DateOptions ty={props.ty as DateType} onChange={props.onChange} />
    </Show>
  </>
);
