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
  shownSeparator,
  TYPE_KINDS,
  typeOf,
  reread,
  validName,
  withEncoding,
  withSeparator,
  withType,
  type ColumnType,
  type Detected,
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
        value={shownSeparator(props.layout.format.separator.value)}
        onInput={(e) => props.onChange(withSeparator(props.layout, e.currentTarget.value))}
      />
    </label>{" "}
    <Origin item={props.layout.format.separator} />{" "}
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

/**
 * A part's layout (decision 0114, point 7), as guessed from a landed file:
 * the series and part it makes (Trino's schema and table), the files'
 * name pattern, how they are read and each column's type, every item
 * marked detected or confirmed. Saving confirms it all and lists the
 * source again with the part's table.
 */
export const LayoutEditor: Component<{
  source: string;
  folder: string;
  file: string;
  guess: Detected;
  onSaved: () => void;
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
  const valid = () => validName(series()) && validName(part());
  const header = async (on: boolean) => {
    setError(undefined);
    setBusy(true);
    try {
      const before = layout();
      const again = await filesApi.detect(
        props.source,
        props.folder,
        props.file,
        hintsFor(before, on),
      );
      setLayout(reread(before, again.layout));
      setNames(again.columns);
      setNotes(again.notes ?? []);
    } catch (e) {
      setError(refusalOf(e) ?? "unavailable");
    } finally {
      setBusy(false);
    }
  };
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
      <div class="qd-files-row">
        <label>
          {t("quality:files.series")}{" "}
          <input value={series()} onInput={(e) => setSeries(e.currentTarget.value)} required />
        </label>{" "}
        <label>
          {t("quality:files.part")}{" "}
          <input value={part()} onInput={(e) => setPart(e.currentTarget.value)} required />
        </label>{" "}
        <label>
          {t("quality:files.pattern")}{" "}
          <input value={pattern()} onInput={(e) => setPattern(e.currentTarget.value)} />
        </label>
      </div>
      <ReadAs
        layout={layout()}
        onChange={setLayout}
        onHeader={(on) => void header(on)}
        busy={busy()}
      />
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
      <button
        type="submit"
        class="fk-btn fk-btn--primary"
        disabled={!valid() || saving() || busy() || !mayConfirm(notes(), oneColumn())}
      >
        {t("quality:files.saveLayout")}
      </button>
    </form>
  );
};
