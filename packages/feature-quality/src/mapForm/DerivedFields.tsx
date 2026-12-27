import {
  createEffect,
  createResource,
  createSignal,
  For,
  on,
  onCleanup,
  Show,
  type Component,
} from "solid-js";
import { toast } from "@knime-orchestador/feature-kit/ui";
import { PreviewRows, usePreview } from "./DerivedPreview";
import { t } from "../i18n";
import { CodeDetails } from "../RuleCode";
import { mapFormApi } from "./api";
import {
  blockOf,
  bodyOf,
  checkOf,
  DERIVED_TYPES,
  emptyRow,
  repeated,
  rowsOf,
  sameAs,
  type DerivedChecked,
  type DerivedRead,
  type DerivedRow,
  type FieldCheck,
} from "./derivedForm";
import { refusal } from "./refusal";

/** How long the form waits after a keystroke before asking the server. */
const CHECK_MS = 400;

/** A row's refusal in words, or nothing. */
function said(row: DerivedRow, c: FieldCheck | undefined, twice: Set<string>): string | undefined {
  if (!row.name.trim()) return t("quality:derived.error.noName");
  if (twice.has(row.name.trim())) return t("quality:derived.error.repeated");
  if (!row.expr.trim()) return t("quality:derived.error.noExpr");
  if (!c?.error) return undefined;
  return t(`quality:derived.error.${c.error}`, {
    at: (c.at ?? 0) + 1,
    subject: c.subject ?? "",
  });
}

/** One row while editing: name, type, expression and description. */
const EditRow: Component<{
  row: DerivedRow;
  error?: string;
  set: (r: DerivedRow) => void;
  remove: () => void;
}> = (props) => {
  const id = (part: string) => `qd-derived-${props.row.id}-${part}`;
  return (
    <li class="qd-derived__row">
      <div class="qd-derived__line">
        <label for={id("name")}>{t("quality:derived.name")}</label>
        <input
          id={id("name")}
          class="fk-input qd-mono"
          value={props.row.name}
          onInput={(e) => props.set({ ...props.row, name: e.currentTarget.value })}
        />
        <label for={id("type")}>{t("quality:derived.type")}</label>
        <select
          id={id("type")}
          class="fk-input"
          value={props.row.type}
          onChange={(e) =>
            props.set({ ...props.row, type: e.currentTarget.value as DerivedRow["type"] })
          }
        >
          <For each={DERIVED_TYPES}>
            {(k) => <option value={k}>{t(`quality:mapForm.silver.${k}`)}</option>}
          </For>
        </select>
        <button type="button" class="fk-btn fk-btn--sm" onClick={() => props.remove()}>
          {t("quality:derived.remove")}
        </button>
      </div>
      <label for={id("expr")}>{t("quality:derived.expr")}</label>
      <input
        id={id("expr")}
        class="fk-input qd-mono"
        value={props.row.expr}
        placeholder={t("quality:derived.exprExample")}
        aria-invalid={props.error ? "true" : undefined}
        aria-describedby={props.error ? id("error") : undefined}
        onInput={(e) => props.set({ ...props.row, expr: e.currentTarget.value })}
      />
      <Show when={props.error}>
        {(e) => (
          <p id={id("error")} class="qd-error" role="alert">
            {e()}
          </p>
        )}
      </Show>
      <label for={id("desc")}>{t("quality:derived.description")}</label>
      <input
        id={id("desc")}
        class="fk-input"
        value={props.row.description}
        onInput={(e) => props.set({ ...props.row, description: e.currentTarget.value })}
      />
    </li>
  );
};

/** The fields read, while not editing. */
const ReadRows: Component<{ read: DerivedRead }> = (props) => (
  <Show
    when={props.read.fields.length > 0}
    fallback={<p class="qd-hint">{t("quality:derived.none")}</p>}
  >
    <table class="table qd-table qd-derived__table">
      <thead>
        <tr>
          <th>{t("quality:derived.name")}</th>
          <th>{t("quality:derived.type")}</th>
          <th>{t("quality:derived.expr")}</th>
          <th>{t("quality:derived.description")}</th>
        </tr>
      </thead>
      <tbody>
        <For each={props.read.fields}>
          {(f) => (
            <tr>
              <td class="qd-mono">{f.name}</td>
              <td>{t(`quality:mapForm.silver.${f.type}`)}</td>
              <td class="qd-mono">{f.expr}</td>
              <td>{f.description ?? ""}</td>
            </tr>
          )}
        </For>
      </tbody>
    </table>
  </Show>
);

/** The rows being edited, each checked by the server, and the actions. */
const Editing: Component<{
  dataset: string;
  read: DerivedRead;
  onSaved: () => void;
  onCancel: () => void;
}> = (props) => {
  const [rows, setRows] = createSignal<DerivedRow[]>(rowsOf(props.read));
  const [checked, setChecked] = createSignal<DerivedChecked>();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string>();
  const preview = usePreview();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let asked = 0;
  onCleanup(() => clearTimeout(timer));

  const twice = () => repeated(rows());
  const errorOf = (r: DerivedRow) => said(r, checkOf(checked(), r.name), twice());
  const valid = () => rows().every((r) => !errorOf(r));

  // Each change asks the server again, a moment after the last keystroke.
  createEffect(
    on(rows, (now) => {
      clearTimeout(timer);
      preview.clear();
      timer = setTimeout(() => {
        const n = ++asked;
        mapFormApi
          .checkDerived(props.dataset, bodyOf(now.filter((r) => r.name.trim())))
          .then((c) => n === asked && setChecked(c))
          .catch((err: unknown) => n === asked && setError(refusal(err)));
      }, CHECK_MS);
    }),
  );

  const set = (next: DerivedRow) => setRows((all) => all.map((r) => (r.id === next.id ? next : r)));

  const save = async () => {
    setBusy(true);
    setError(undefined);
    try {
      await mapFormApi.saveDerived(props.dataset, bodyOf(rows()));
      toast("success", t("quality:derived.saved"));
      props.onSaved();
    } catch (err) {
      setError(refusal(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <p class="qd-hint">
        {t("quality:derived.reads", { fields: props.read.mapped.map((m) => m.field).join(", ") })}
      </p>
      <p class="qd-hint">
        {t("quality:derived.functions", { functions: props.read.functions.join(", ") })}
      </p>
      <ul class="qd-derived__rows">
        <For each={rows()}>
          {(row) => (
            <EditRow
              row={row}
              error={errorOf(row)}
              set={set}
              remove={() => setRows((all) => all.filter((x) => x.id !== row.id))}
            />
          )}
        </For>
      </ul>
      <div class="qd-derived__actions">
        <button
          type="button"
          class="fk-btn fk-btn--sm"
          onClick={() => setRows((all) => [...all, emptyRow()])}
        >
          {t("quality:derived.add")}
        </button>
        <button
          type="button"
          class="fk-btn fk-btn--sm"
          disabled={!checked()?.preview || !valid()}
          title={checked()?.preview ? undefined : t("quality:derived.previewNone")}
          onClick={() => {
            const p = checked()?.preview;
            if (p) void preview.run(p.statement);
          }}
        >
          {t("quality:derived.preview")}
        </button>
        <button
          type="button"
          class="fk-btn fk-btn--primary"
          disabled={busy() || !valid() || sameAs(rows(), props.read)}
          onClick={() => void save()}
        >
          {t("quality:derived.save")}
        </button>
        <button type="button" class="fk-btn" onClick={() => props.onCancel()}>
          {t("quality:derived.cancel")}
        </button>
      </div>
      <Show when={preview.preview()}>{(p) => <PreviewRows preview={p()} />}</Show>
      <Show when={error()}>{(e) => <p class="qd-error">{e()}</p>}</Show>
      <Show when={rows().length > 0}>
        <CodeDetails id="derived" code={blockOf(rows())} />
      </Show>
    </>
  );
};

/**
 * A dataset's derived fields (decision 0114, amendment of 2026-12-27,
 * ruling 7): read from `main`, edited in rows, each expression checked by
 * the server as it is written (its refusal under the field), previewed on
 * the newest cut through the console (as the person, masked as the console
 * masks) and saved to `main`. Shown only to whoever may change them
 * (`quality:ManageDatasets`, as the save); a refusal to read hides it.
 * A field added later stays empty in the cuts made before it.
 */
export const DerivedFields: Component<{ dataset: string; onSaved?: () => void }> = (props) => {
  const [read, { refetch }] = createResource(() => props.dataset, mapFormApi.derived);
  const [editing, setEditing] = createSignal(false);
  return (
    <Show when={!read.error && read()}>
      {(r) => (
        <section class="qd-derived" aria-labelledby={`qd-derived-${props.dataset}`}>
          <header class="qd-derived__head">
            <h3 id={`qd-derived-${props.dataset}`}>{t("quality:derived.title")}</h3>
            <Show when={!editing()}>
              <button type="button" class="fk-btn fk-btn--sm" onClick={() => setEditing(true)}>
                {t("quality:derived.edit")}
              </button>
            </Show>
          </header>
          <p class="qd-hint">{t("quality:derived.hint")}</p>
          <p class="qd-hint">{t("quality:derived.earlierCuts")}</p>
          <Show
            when={editing()}
            fallback={
              <>
                <ReadRows read={r()} />
                <Show when={r().fields.length > 0}>
                  <CodeDetails id="derived" code={blockOf(rowsOf(r()))} />
                </Show>
              </>
            }
          >
            <Editing
              dataset={props.dataset}
              read={r()}
              onCancel={() => setEditing(false)}
              onSaved={() => {
                setEditing(false);
                void refetch();
                props.onSaved?.();
              }}
            />
          </Show>
        </section>
      )}
    </Show>
  );
};
