import { encodingKey, standardEncoding } from "./standardNames";
import { createSignal, For, Show, type Component } from "solid-js";
import {
  ENCODINGS,
  filesApi,
  hintsFor,
  LOW_CONFIDENCE,
  mayConfirm,
  originOf,
  rereadOn,
  sheetHints,
  sheetOf,
  shownSeparator,
  reread,
  validName,
  withEncoding,
  withSeparator,
  type DelimitedFormat,
  type Detected,
  type Hints,
  type Item,
  type Layout,
} from "./filesApi";
import { t } from "./i18n";
import { LayoutColumns } from "./LayoutColumns";
import { LayoutFixed } from "./LayoutFixed";
import { alsoSheets, fixedOf, withAlsoSheets } from "./layoutModel";
import { LayoutPreview } from "./LayoutPreview";
import { refusedWith } from "./reason";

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
        value={standardEncoding(props.layout.encoding.value)}
        onChange={(e) => props.onChange(withEncoding(props.layout, e.currentTarget.value))}
      >
        <For each={ENCODINGS}>
          {(c) => <option value={c}>{t(`quality:files.encodings.${encodingKey(c)}`)}</option>}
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
  onAlso: (also: string[]) => void;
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
                      {t("quality:files.sheet.rows", { name: s.name, rows: s.rows, count: s.rows })}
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
          <Show when={props.sheets.length > 1}>
            <div class="qd-files-row">
              {t("quality:files.layout.alsoSheets")}{" "}
              <For each={props.sheets.filter((s) => s.name !== sheet().sheet.value)}>
                {(s) => (
                  <label class="qd-inline">
                    <input
                      type="checkbox"
                      checked={alsoSheets(props.layout).includes(s.name)}
                      onChange={(e) => {
                        const now = alsoSheets(props.layout).filter((x) => x !== s.name);
                        props.onAlso(e.currentTarget.checked ? [...now, s.name] : now);
                      }}
                    />{" "}
                    {s.name}
                  </label>
                )}
              </For>
            </div>
          </Show>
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
  onFixed: () => void;
  busy: boolean;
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
      </label>{" "}
      <button type="button" class="fk-btn" disabled={props.busy} onClick={() => props.onFixed()}>
        {t("quality:files.layout.readFixed")}
      </button>
    </div>
  </Show>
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
/** Whether the guess may be saved: read as fixed width, it is not one column. */
const savable = (l: Layout, notes: string[], oneColumn: boolean) =>
  !!fixedOf(l) || mayConfirm(notes, oneColumn);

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

/**
 * How the file is read, by its kind: delimited text, a workbook's sheets,
 * or fixed width (offered when no separator was found).
 */
const Reading: Component<{
  layout: Layout;
  sheets: { name: string; rows: number }[];
  notes: string[];
  oneColumn: boolean;
  busy: boolean;
  onChange: (l: Layout) => void;
  onHeader: (header: boolean) => void;
  onRead: (sheet: string, firstRow?: number) => void;
  onOneColumn: (v: boolean) => void;
  onFixed: () => void;
}> = (props) => (
  <>
    <Show
      when={sheetOf(props.layout)}
      fallback={
        <Show when={!fixedOf(props.layout)}>
          <ReadAs
            layout={props.layout}
            onChange={props.onChange}
            onHeader={props.onHeader}
            busy={props.busy}
          />
        </Show>
      }
    >
      <SheetAs
        layout={props.layout}
        sheets={props.sheets}
        onRead={props.onRead}
        onHeader={props.onHeader}
        onAlso={(also) => props.onChange(withAlsoSheets(props.layout, also))}
        busy={props.busy}
      />
    </Show>
    <NoSeparator
      notes={fixedOf(props.layout) ? [] : props.notes}
      oneColumn={props.oneColumn}
      onOneColumn={props.onOneColumn}
      onFixed={props.onFixed}
      busy={props.busy}
    />
    <LayoutFixed layout={props.layout} onChange={props.onChange} />
  </>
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
  const [notes, setNotes] = createSignal(props.guess.notes ?? []);
  const [oneColumn, setOneColumn] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [series, setSeries] = createSignal(props.guess.suggestion.series);
  const [part, setPart] = createSignal(props.guess.suggestion.part);
  const [pattern, setPattern] = createSignal(props.guess.suggestion.pattern);
  const [error, setError] = createSignal<{ e: unknown }>();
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
      setNotes(out.notes ?? []);
      if (out.sheets?.length) setSheets(out.sheets);
    } catch (e) {
      setError({ e });
    } finally {
      setBusy(false);
    }
  };
  const header = (on: boolean) => {
    const before = layout();
    void again(hintsFor(before, on), (l) => reread(before, l));
  };
  const fixedWidth = () =>
    void again({ encoding: layout().encoding.value, fixed_width: true }, (l) => l);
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
      setError({ e });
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
      <Reading
        layout={layout()}
        sheets={sheets()}
        notes={notes()}
        oneColumn={oneColumn()}
        busy={busy()}
        onChange={setLayout}
        onHeader={header}
        onRead={readOn}
        onOneColumn={setOneColumn}
        onFixed={fixedWidth}
      />
      <LayoutColumns layout={layout()} onChange={setLayout} />
      <LayoutPreview
        source={props.source}
        folder={props.folder}
        file={props.file}
        layout={layout()}
      />
      <Show when={!valid()}>
        <p class="qd-error">{t("quality:files.badName")}</p>
      </Show>
      <Show when={error()}>
        {(err) => <p class="qd-error">{refusedWith("quality:files.refused", err().e)}</p>}
      </Show>
      <SaveRow
        disabled={!valid() || saving() || busy() || !savable(layout(), notes(), oneColumn())}
        onCancel={props.onCancel}
      />
    </form>
  );
};
