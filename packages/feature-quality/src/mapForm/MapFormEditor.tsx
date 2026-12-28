import { createResource, createSignal, For, Show, type Component } from "solid-js";
import { useNavigate } from "@solidjs/router";
import { DraftOffer, toast } from "@knime-orchestador/feature-kit/ui";
import { drafted, draftsOf, mappingsChanged } from "../explorerCache";
import { t } from "../i18n";
import { mapFormApi, type ChangeIn, type MapFormOut } from "./api";
import { AddedPanel, added } from "./AddedPanel";
import { DerivedFields } from "./DerivedFields";
import { ExportChanges } from "./ExportChanges";
import { subject } from "./changeSet";
import { editorDraft, editsOf } from "./editorDraft";
import { NewRow, SaveBar, Toolbar } from "./EditorParts";
import { closeForm } from "./host";
import { FieldPanel } from "./FieldPanel";
import { FieldRow, type ToRules } from "./FieldRow";
import { addAddress, draftOf, rulesAddress, type DraftOfFile } from "./fieldRules";
import { refusal } from "./refusal";

type Add = Extract<ChangeIn, { op: "add_field" }>;

/** Under the fields: the derived fields, then what is left to export. */
const Below: Component<{ dataset: string; version: string; onSaved: () => void }> = (props) => (
  <>
    <DerivedFields dataset={props.dataset} onSaved={props.onSaved} />
    <ExportChanges dataset={props.dataset} version={props.version} />
  </>
);

/** The panel of what is opened: a mapped field, or a column being added. */
const Opened: Component<{
  f: MapFormOut;
  name: string;
  changes: ChangeIn[];
  editing: boolean;
  change: (c: ChangeIn) => void;
  drop: (m: (c: ChangeIn) => boolean) => void;
  replace: (was: ChangeIn, next: ChangeIn) => void;
  onClose: () => void;
}> = (props) => {
  const mapped = () => props.f.fields.find((x) => x.field === props.name);
  const unmapped = () => props.f.unmapped.find((u) => u.proposal.column === props.name);
  const add = () =>
    props.changes.find((c): c is Add => c.op === "add_field" && c.column === props.name);
  return (
    <Show
      when={mapped()}
      fallback={
        <Show when={unmapped() && add()}>
          <AddedPanel
            u={unmapped()!}
            add={add()!}
            replace={(next) => props.replace(add()!, next)}
            onClose={props.onClose}
          />
        </Show>
      }
    >
      {(m) => (
        <FieldPanel
          form={props.f}
          field={m()}
          changes={props.changes}
          editing={props.editing}
          change={props.change}
          drop={props.drop}
          onClose={props.onClose}
        />
      )}
    </Show>
  );
};

const COLUMNS = [
  "field",
  "column",
  "type",
  "key",
  "roles",
  "dimensions",
  "validations",
  "state",
  "options",
];

/** The columns whose header says what they count (a tooltip). */
const HINTED = ["dimensions", "validations", "state"];

/** The fields' table: the mapped ones, then the columns being added. */
const Fields: Component<{
  f: MapFormOut;
  changes: ChangeIn[];
  editing: boolean;
  drafts: DraftOfFile[];
  rules: (field: string) => ToRules;
  open: (name: string) => void;
  change: (c: ChangeIn) => void;
  drop: (m: (c: ChangeIn) => boolean) => void;
}> = (props) => (
  <div class="qd-map-fields">
    <table class="table table--grid qd-table qd-map-table">
      <thead>
        <tr>
          <For each={COLUMNS}>
            {(c) => (
              <th
                class={`qd-map-col--${c}`}
                title={HINTED.includes(c) ? t(`quality:mapForm.colHint.${c}`) : undefined}
              >
                {t(`quality:mapForm.col.${c}`)}
              </th>
            )}
          </For>
        </tr>
      </thead>
      <tbody>
        <For each={props.f.fields}>
          {(field) => (
            <FieldRow
              form={props.f}
              f={field}
              changes={props.changes}
              editing={props.editing}
              draft={draftOf(props.drafts, field.field)}
              rules={props.rules(field.field)}
              open={() => props.open(field.field)}
              remove={(on) =>
                on
                  ? props.change({ op: "remove_field", field: field.field })
                  : props.drop((c) => c.op === "remove_field" && c.field === field.field)
              }
            />
          )}
        </For>
        <For each={props.changes.filter((c): c is Add => c.op === "add_field")}>
          {(c) => (
            <NewRow
              column={c.column}
              open={() => props.open(c.column)}
              drop={() => props.drop((x) => subject(x) === c.column)}
            />
          )}
        </For>
      </tbody>
    </table>
  </div>
);

/** The table's columns not mapped nor being added. */
const unmappedLeft = (f: MapFormOut, changes: ChangeIn[]) =>
  f.unmapped.filter(
    (u) => !changes.some((c) => c.op === "add_field" && c.column === u.proposal.column),
  );

/**
 * The rows' way to the field's rules: the rules page's editor, the map
 * form closed (it is reopened from there with "Volver al mapeo", read
 * again); not while the mapping holds unsaved changes. And the dataset's
 * open drafts, for the rows' _Estado_ (none when they may not be read).
 */
function createToRules(
  dataset: () => string,
  form: () => MapFormOut | undefined,
  dirty: () => boolean,
) {
  const navigate = useNavigate();
  const [drafts] = createResource(
    () => ({ dataset: dataset(), n: drafted() }),
    ({ dataset }) => draftsOf(dataset).catch(() => [] as DraftOfFile[]),
  );
  const leave = (address: string | undefined) => {
    if (!address) return;
    closeForm();
    navigate(address);
  };
  const rules = (field: string): ToRules => {
    const f = form();
    const writes = !!f && (f.may.edit_rules || f.may.approve);
    return {
      blocked: dirty(),
      writes,
      go: () => {
        const mapped = f?.fields.find((x) => x.field === field);
        // Read before closing: the form's props go stale once it is closed.
        if (mapped) leave(rulesAddress(dataset(), mapped, writes));
      },
      add: addAddress(dataset(), field) ? () => leave(addAddress(dataset(), field)) : undefined,
    };
  };
  return { rules, drafts: () => drafts() ?? [] };
}

/**
 * A mapped dataset's form (decision 0111, point 3): its fields as `main`
 * has them, read-only until "Editar"; edits accumulate as one change set,
 * saved live or as a draft by who may approve rules.
 */
export const MapFormEditor: Component<{ dataset: string }> = (props) => {
  const [form, { refetch }] = createResource(() => props.dataset, mapFormApi.read);
  const [changes, setChanges] = createSignal<ChangeIn[]>([]);
  const [editing, setEditing] = createSignal(false);
  const [opened, setOpened] = createSignal<string>();
  const [error, setError] = createSignal<string>();
  const [busy, setBusy] = createSignal(false);
  const { change, drop, replace } = editsOf(setChanges);
  const draft = editorDraft(() => props.dataset, form, changes, setChanges, setEditing);
  const toRules = createToRules(
    () => props.dataset,
    form,
    () => changes().length > 0,
  );

  const save = async (f: MapFormOut) => {
    setBusy(true);
    setError(undefined);
    try {
      const out = await mapFormApi.save(props.dataset, f.commit, changes());
      const which = out.draft ? "draft" : "live";
      toast(
        "success",
        t(`quality:mapForm.saved.${which}`, { dataset: f.dataset, draft: out.draft }),
      );
      setChanges([]);
      setOpened(undefined);
      mappingsChanged();
      await refetch();
      await draft.done();
    } catch (err) {
      setError(refusal(err));
    } finally {
      setBusy(false);
    }
  };

  const dashboard = async (shown: boolean) => {
    try {
      await mapFormApi.dashboard(props.dataset, shown);
      const state = t(shown ? "quality:mapForm.dashboardOn" : "quality:mapForm.dashboardOff");
      toast("success", t("quality:mapForm.dashboardSaved", { state }));
      await refetch();
    } catch (err) {
      setError(refusal(err));
    }
  };

  return (
    <Show
      when={form()}
      fallback={<p>{form.error ? t("quality:mapForm.loadError") : t("quality:mapForm.loading")}</p>}
    >
      {(f) => (
        <div class="qd-map-editor">
          <DraftOffer draft={draft} />
          <Toolbar
            f={f()}
            editing={editing()}
            unmapped={unmappedLeft(f(), changes())}
            onEdit={() => setEditing(true)}
            onDashboard={(shown) => void dashboard(shown)}
            onAdd={(u) => {
              change(added(u));
              setOpened(u.proposal.column);
            }}
          />
          <div class="qd-map-editor-body">
            <Fields
              f={f()}
              changes={changes()}
              editing={editing()}
              drafts={toRules.drafts()}
              rules={toRules.rules}
              open={setOpened}
              change={change}
              drop={drop}
            />
            <Show when={opened()}>
              {(name) => (
                <Opened
                  f={f()}
                  name={name()}
                  changes={changes()}
                  editing={editing()}
                  change={change}
                  drop={drop}
                  replace={replace}
                  onClose={() => setOpened(undefined)}
                />
              )}
            </Show>
          </div>
          <Show when={error()}>{(e) => <p class="qd-error">{e()}</p>}</Show>
          <Show when={editing()}>
            <SaveBar f={f()} changes={changes()} busy={busy()} onSave={() => void save(f())} />
          </Show>
          <Below dataset={props.dataset} version={f().commit} onSaved={() => void refetch()} />
        </div>
      )}
    </Show>
  );
};
