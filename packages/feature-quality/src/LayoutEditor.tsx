import { createSignal, For, Show, type Component } from "solid-js";
import {
  DATE_FORMATS,
  ENCODINGS,
  filesApi,
  hintsFor,
  LOW_CONFIDENCE,
  mayConfirm,
  originOf,
  refusalOf,
  rereadOn,
  sheetHints,
  sheetOf,
  shownSeparator,
  TYPE_KINDS,
  typeOf,
  reread,
  validName,
  withEncoding,
  withSeparator,
  withType,
  type ColumnType,
  type DelimitedFormat,
  type Detected,
  type Hints,
  type Item,
  type Layout,
  type TypeKind,
} from "./filesApi";
import { t } from "./i18n";

/** How an item came, beside it: detected with its confidence, or confirmed. */
const Origin: Component<{ item: Item<unknown> }> = (props) => {
  const o = () => originOf(props.item);
  const low = () => o().origin === "detected" && (o().n ?? 0) < LOW_CONFIDENCE;
  return (
    <small
      class={o().origin === "detected" ? "qd-pill" : "qd-hint"}
      classList={{ "qd-pill--warning": low() }}
      title={low() ? t("quality:files.detectedLow") : undefined}
    >
      {o().origin === "detected"
        ? t("quality:files.detected", { n: o().n })
        : t("quality:files.confirmed")}
    </small>
  );
};

/** A column's type: its kind, and its decimal mark or date format. */
const TypeCell: Component<{ ty: ColumnType; onChange: (ty: ColumnType) => void }> = (props) => (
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
    <Show when={props.ty.kind === "decimal" && props.ty}>
      {(d) => (
        <select
          aria-label={t("quality:files.point")}
          value={(d() as { point: string }).point}
          onChange={(e) =>
            props.onChange({
              ...(d() as ColumnType & { kind: "decimal" }),
              point: e.currentTarget.value,
            })
          }
        >
          <option value=",">{t("quality:files.comma")}</option>
          <option value=".">{t("quality:files.dot")}</option>
        </select>
      )}
    </Show>
    <Show when={props.ty.kind === "date"}>
      <select
        aria-label={t("quality:files.dateFormat")}
        value={(props.ty as { format: string }).format}
        onChange={(e) =>
          props.onChange({
            kind: "date",
            format: e.currentTarget.value as "dmy" | "iso" | "compact",
          })
        }
      >
        <For each={DATE_FORMATS}>
          {(f) => <option value={f}>{t(`quality:files.dates.${f}`)}</option>}
        </For>
      </select>
    </Show>
  </>
);

/**
 * How the files are read: encoding, separator, header, each with its
 * origin. Switching the header reads the file again (`onHeader`): its
 * columns named from the first line, or `col_N`.
 */
const ReadAs: Component<{
  layout: Layout;
  onChange: (l: Layout) => void;
  onHeader: (header: boolean) => void;
  busy: boolean;
}> = (props) => (
  <div class="qd-files-row">
    <label>
      {t("quality:files.encoding")}{" "}
      <select
        value={props.layout.encoding.value}
        onChange={(e) => props.onChange(withEncoding(props.layout, e.currentTarget.value))}
      >
        <For each={ENCODINGS}>
          {(c) => <option value={c}>{t(`quality:files.encodings.${c}`)}</option>}
        </For>
      </select>
    </label>{" "}
    <Origin item={props.layout.encoding} />{" "}
    <label>
      {t("quality:files.separator")}{" "}
      <input
        size="3"
        value={shownSeparator((props.layout.format as DelimitedFormat).separator.value)}
        onInput={(e) => props.onChange(withSeparator(props.layout, e.currentTarget.value))}
      />
    </label>{" "}
    <Origin item={(props.layout.format as DelimitedFormat).separator} />{" "}
    <label>
      <input
        type="checkbox"
        checked={props.layout.header.value}
        disabled={props.busy}
        onChange={(e) => props.onHeader(e.currentTarget.checked)}
      />{" "}
      {t("quality:files.header")}
    </label>{" "}
    <Origin item={props.layout.header} />
    <Show when={props.busy}>
      {" "}
      <small class="qd-hint">{t("quality:files.rereading")}</small>
    </Show>
  </div>
);

/**
 * How a workbook is read: its sheet (one per series) and the row its table
 * starts at, each with its origin, and the header. Changing the sheet or
 * the first row reads the file again (`onRead`); the header too.
 */
const SheetAs: Component<{
  layout: Layout;
  sheets: { name: string; rows: number }[];
  onRead: (sheet: string, firstRow?: number) => void;
  onHeader: (header: boolean) => void;
  busy: boolean;
}> = (props) => {
  const f = () => sheetOf(props.layout);
  return (
    <Show when={f()}>
      {(sheet) => (
        <>
          <p class="qd-hint">{t("quality:files.sheet.hint")}</p>
          <div class="qd-files-row">
            <label>
              {t("quality:files.sheet.label")}{" "}
              <select
                value={sheet().sheet.value}
                disabled={props.busy}
                onChange={(e) => props.onRead(e.currentTarget.value)}
              >
                <For each={props.sheets}>
                  {(s) => (
                    <option value={s.name}>
                      {t("quality:files.sheet.rows", { name: s.name, rows: s.rows })}
                    </option>
                  )}
                </For>
              </select>
            </label>{" "}
            <Origin item={sheet().sheet} />{" "}
            <label title={t("quality:files.sheet.firstRowHint")}>
              {t("quality:files.sheet.firstRow")}{" "}
              <input
                type="number"
                min="1"
                size="4"
                value={sheet().first_row.value}
                disabled={props.busy}
                onChange={(e) => {
                  const n = Number.parseInt(e.currentTarget.value, 10);
                  props.onRead(sheet().sheet.value, Number.isFinite(n) && n > 0 ? n : undefined);
                }}
              />
            </label>{" "}
            <Origin item={sheet().first_row} />{" "}
            <label>
              <input
                type="checkbox"
                checked={props.layout.header.value}
                disabled={props.busy}
                onChange={(e) => props.onHeader(e.currentTarget.checked)}
              />{" "}
              {t("quality:files.header")}
            </label>{" "}
            <Origin item={props.layout.header} />
            <Show when={props.busy}>
              {" "}
              <small class="qd-hint">{t("quality:files.rereading")}</small>
            </Show>
          </div>
        </>
      )}
    </Show>
  );
};

/**
 * A file read with no separator: said so (fixed width is not read yet),
 * and saved only once the person says it has a single column.
 */
const NoSeparator: Component<{
  notes: string[];
  oneColumn: boolean;
  onOneColumn: (v: boolean) => void;
}> = (props) => (
  <Show when={props.notes.includes("no_separator")}>
    <div class="qd-files-warning" role="alert">
      <p>
        {t(
          props.notes.includes("fixed_width")
            ? "quality:files.notes.fixed_width"
            : "quality:files.notes.no_separator",
        )}
      </p>
      <label>
        <input
          type="checkbox"
          checked={props.oneColumn}
          onChange={(e) => props.onOneColumn(e.currentTarget.checked)}
        />{" "}
        {t("quality:files.oneColumn")}
      </label>
    </div>
  </Show>
);

/** Each column: its name in the file and in Trino, its type and its origin. */
const Columns: Component<{
  layout: Layout;
  names: string[];
  onChange: (l: Layout) => void;
}> = (props) => (
  <div class="qd-scroll">
    <table class="qd-table">
      <thead>
        <tr>
          <th>{t("quality:files.column")}</th>
          <th>{t("quality:files.trinoName")}</th>
          <th>{t("quality:files.type")}</th>
          <th />
        </tr>
      </thead>
      <tbody>
        <For each={props.layout.columns}>
          {(c, i) => (
            <tr>
              <td>{c.name}</td>
              <td class="qd-mono">{props.names[i()]}</td>
              <td>
                <TypeCell
                  ty={c.type.value}
                  onChange={(ty) => props.onChange(withType(props.layout, i(), ty))}
                />
              </td>
              <td>
                <Origin item={c.type} />
              </td>
            </tr>
          )}
        </For>
      </tbody>
    </table>
  </div>
);

/** The series and part a layout makes, and its files' name pattern. */
const Names: Component<{
  series: string;
  part: string;
  pattern: string;
  onSeries: (v: string) => void;
  onPart: (v: string) => void;
  onPattern: (v: string) => void;
}> = (props) => (
  <div class="qd-files-row">
    <label>
      {t("quality:files.series")}{" "}
      <input value={props.series} onInput={(e) => props.onSeries(e.currentTarget.value)} required />
    </label>{" "}
    <label>
      {t("quality:files.part")}{" "}
      <input value={props.part} onInput={(e) => props.onPart(e.currentTarget.value)} required />
    </label>{" "}
    <label>
      {t("quality:files.pattern")}{" "}
      <input value={props.pattern} onInput={(e) => props.onPattern(e.currentTarget.value)} />
    </label>
  </div>
);

/**
 * A part's layout (decision 0114, point 7), as guessed from a landed file:
 * the series and part it makes (Trino's schema and table), the files'
 * name pattern, how they are read and each column's type, every item
 * marked detected or confirmed. Saving confirms it all and lists the
 * source again with the part's table.
 */
/** _Save_ the format, and _Cancel_ beside it when the caller offers one. */
const SaveRow: Component<{ disabled: boolean; onCancel?: () => void }> = (props) => (
  <div class="qd-end">
    <Show when={props.onCancel}>
      {(cancel) => (
        <button type="button" class="fk-btn" onClick={() => cancel()()}>
          {t("quality:common.cancel")}
        </button>
      )}
    </Show>
    <button type="submit" class="fk-btn fk-btn--primary" disabled={props.disabled}>
      {t("quality:files.saveLayout")}
    </button>
  </div>
);

export const LayoutEditor: Component<{
  source: string;
  folder: string;
  file: string;
  guess: Detected;
  onSaved: () => void;
  /** When given, a _Cancel_ beside _Save_. */
  onCancel?: () => void;
}> = (props) => {
  const [layout, setLayout] = createSignal(props.guess.layout);
  const [names, setNames] = createSignal(props.guess.columns);
  const [notes, setNotes] = createSignal(props.guess.notes ?? []);
  const [oneColumn, setOneColumn] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [series, setSeries] = createSignal(props.guess.suggestion.series);
  const [part, setPart] = createSignal(props.guess.suggestion.part);
  const [pattern, setPattern] = createSignal(props.guess.suggestion.pattern);
  const [error, setError] = createSignal<string>();
  const [saving, setSaving] = createSignal(false);
  const [sheets, setSheets] = createSignal(props.guess.sheets ?? []);
  const valid = () => validName(series()) && validName(part());
  /** Reads the file again with `hints`; `next` makes the layout from the answer. */
  const again = async (hints: Hints, next: (again: Layout) => Layout) => {
    setError(undefined);
    setBusy(true);
    try {
      const out = await filesApi.detect(props.source, props.folder, props.file, hints);
      setLayout(next(out.layout));
      setNames(out.columns);
      setNotes(out.notes ?? []);
      if (out.sheets?.length) setSheets(out.sheets);
    } catch (e) {
      setError(refusalOf(e) ?? "unavailable");
    } finally {
      setBusy(false);
    }
  };
  const header = (on: boolean) => {
    const before = layout();
    void again(hintsFor(before, on), (l) => reread(before, l));
  };
  const readOn = (sheet: string, firstRow?: number) =>
    void again(sheetHints(sheet, firstRow), (l) => rereadOn(l, firstRow !== undefined));
  const save = async () => {
    setError(undefined);
    setSaving(true);
    try {
      await filesApi.save(props.source, series(), part(), {
        folder: props.folder,
        pattern: pattern(),
        layout: layout(),
        detected_from: props.file,
      });
      props.onSaved();
    } catch (e) {
      setError(refusalOf(e) ?? "unavailable");
    } finally {
      setSaving(false);
    }
  };
  return (
    <form
      class="qd-files-layout"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <p class="qd-hint">{t("quality:files.layoutHint", { file: props.file })}</p>
      <Names
        series={series()}
        part={part()}
        pattern={pattern()}
        onSeries={setSeries}
        onPart={setPart}
        onPattern={setPattern}
      />
      <Show
        when={sheetOf(layout())}
        fallback={<ReadAs layout={layout()} onChange={setLayout} onHeader={header} busy={busy()} />}
      >
        <SheetAs
          layout={layout()}
          sheets={sheets()}
          onRead={readOn}
          onHeader={header}
          busy={busy()}
        />
      </Show>
      <NoSeparator notes={notes()} oneColumn={oneColumn()} onOneColumn={setOneColumn} />
      <Columns layout={layout()} names={names()} onChange={setLayout} />
      <Show when={!valid()}>
        <p class="qd-error">{t("quality:files.badName")}</p>
      </Show>
      <Show when={error()}>
        {(code) => (
          <p class="qd-error">{t(`quality:files.refused.${code()}`, { defaultValue: code() })}</p>
        )}
      </Show>
      <SaveRow
        disabled={!valid() || saving() || busy() || !mayConfirm(notes(), oneColumn())}
        onCancel={props.onCancel}
      />
    </form>
  );
};
