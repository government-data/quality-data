import { createResource, createSignal, For, Show, type Component } from "solid-js";
import { buildDraftKey, useDraft } from "@knime-orchestador/feature-kit";
import { DraftOffer, Modal } from "@knime-orchestador/feature-kit/ui";
import { sourcesApi, type DeclaredSource, type Driver, type Refusal, type SourceView } from "./api";
import { FilesLocation } from "./FilesLocation";
import { SameEngineNote } from "./SameEngine";
import { SourceDashboardField } from "./SourceDashboardControl";
import { placeMissing } from "./filesLocation";
import { t } from "./i18n";
import {
  draftFields,
  driverLabel,
  fieldHint,
  fieldLabel,
  missing,
  refusalText,
  saveRefusal,
  shownFields,
  type ServerTaken,
  sourceBody,
  validName,
} from "./sources";

/** What the form still needs before it may be saved: the driver's fields, and a files source's place. */
function lackingOf(
  d: Driver | undefined,
  values: Record<string, string>,
  stored: string[],
): string[] {
  if (!d) return [];
  const location = d.id === "files" ? placeMissing(values, stored) : [];
  return [...missing(d, values, stored), ...location];
}

/**
 * A source's form (decision 0036): its fields come from the driver catalog,
 * so a new engine needs no change here. Editing, the stored secrets show
 * empty and are kept unless written again; nothing secret ever comes back.
 * From a declaration of the configuration, its name, driver and fields are
 * filled in: the credentials are what is left to write.
 */
type FormProps = {
  drivers: Driver[];
  editing?: SourceView;
  declared?: DeclaredSource;
  /** Said above the fields (a table's "Editar conexión": every dataset reading it changes). */
  notice?: string;
  onClose: () => void;
  onSaved: (message: string, name: string) => void;
};

/**
 * The form, or, once a refusal named the source that already links its
 * server (decision 0108) and it was opened, that source's form instead.
 */
export const SourceForm: Component<FormProps> = (props) => {
  const [other, setOther] = createSignal<SourceView>();
  return (
    <Show when={other()} keyed fallback={<OneSourceForm {...props} onOpen={setOther} />}>
      {(o) => (
        <OneSourceForm
          drivers={props.drivers}
          editing={o}
          onClose={props.onClose}
          onSaved={props.onSaved}
          onOpen={setOther}
        />
      )}
    </Show>
  );
};

const OneSourceForm: Component<FormProps & { onOpen: (source: SourceView) => void }> = (props) => {
  const from = props.editing ?? props.declared;
  const first = from?.driver ?? props.drivers[0]?.id ?? "";
  const [name, setName] = createSignal(from?.name ?? "");
  const [driverId, setDriverId] = createSignal(first);
  const [values, setValues] = createSignal<Record<string, string>>({
    ...(from?.fields ?? {}),
  });
  const [refusals, setRefusals] = createSignal<Refusal[]>([]);
  const [failed, setFailed] = createSignal<string>();
  const [taken, setTaken] = createSignal<ServerTaken>();
  const [saving, setSaving] = createSignal(false);
  const driver = () => props.drivers.find((d) => d.id === driverId());
  const stored = () => props.editing?.secrets ?? [];
  const lacking = () => lackingOf(driver(), values(), stored());
  const set = (key: string, value: string) => setValues({ ...values(), [key]: value });

  // What was typed and not saved survives the session's end; the
  // credentials (user and password) never leave the browser.
  const draft = useDraft(
    buildDraftKey("/quality/sources", "source", from?.name ?? "new"),
    () => ({ name: name(), driver: driverId(), fields: draftFields(driver(), values()) }),
    {
      restore: (kept) => {
        if (!from && typeof kept.name === "string") setName(kept.name);
        if (typeof kept.driver === "string" && props.drivers.some((d) => d.id === kept.driver))
          setDriverId(kept.driver);
        const fields = (kept.fields ?? {}) as Record<string, unknown>;
        const text = Object.entries(fields).filter(([, v]) => typeof v === "string");
        setValues({ ...values(), ...(Object.fromEntries(text) as Record<string, string>) });
      },
    },
  );
  const cancel = () => {
    void draft.done();
    props.onClose();
  };
  const save = async (e: Event) => {
    e.preventDefault();
    const d = driver();
    if (!d) return;
    setSaving(true);
    setRefusals([]);
    setFailed(undefined);
    setTaken(undefined);
    try {
      await sourcesApi.put(name(), sourceBody(d, values()));
      await draft.done();
      props.onSaved(
        t(props.editing ? "quality:sources.updated" : "quality:sources.created", { name: name() }),
        name(),
      );
    } catch (err) {
      const why = saveRefusal(err);
      if (why.refusals) setRefusals(why.refusals);
      else setFailed(why.text);
      setTaken(why.taken);
    } finally {
      setSaving(false);
    }
  };

  return (
    <Modal open title={from ? from.name : t("quality:sources.new")} onClose={props.onClose}>
      <form ref={draft.attach} class="qd-form" onSubmit={(e) => void save(e)}>
        <DraftOffer draft={draft} />
        <Above notice={props.notice} editing={props.editing} onOpen={props.onOpen} />
        <Show when={!from}>
          <NameField name={name()} onInput={setName} />
        </Show>
        <label class="qd-field">
          <span>{t("quality:sources.driver")}</span>
          <select value={driverId()} onChange={(e) => setDriverId(e.currentTarget.value)}>
            <For each={props.drivers}>{(d) => <option value={d.id}>{driverLabel(d)}</option>}</For>
          </select>
          <Show when={driverId() === "files"}>
            <small>{t("quality:sources.filesHint")}</small>
          </Show>
        </label>
        <Show when={driver()}>
          {(d) => <DriverFields driver={d()} values={values()} stored={stored()} onInput={set} />}
        </Show>
        <Show when={driverId() === "files"}>
          <FilesLocation source={name()} values={values()} stored={stored()} onValues={setValues} />
        </Show>
        <Show when={props.editing}>{(e) => <SourceDashboardField source={e().name} />}</Show>
        <Notices refusals={refusals()} failed={failed()} lacking={lacking()} />
        <OpenTaken taken={taken()} onOpen={(v) => void draft.done().then(() => props.onOpen(v))} />
        <div class="qd-actions">
          <button type="button" class="fk-btn" onClick={cancel}>
            {t("quality:common.cancel")}
          </button>
          <button
            type="submit"
            class="fk-btn fk-btn--primary"
            disabled={saving() || lacking().length > 0 || !validName(name())}
          >
            {t("quality:common.save")}
          </button>
        </div>
      </form>
    </Modal>
  );
};

/**
 * Said above the fields: the caller's notice, and the warning of a source
 * on another source's engine, with that source to open.
 */
const Above: Component<{
  notice: string | undefined;
  editing: SourceView | undefined;
  onOpen: (source: SourceView) => void;
}> = (props) => (
  <>
    <Show when={props.notice}>{(n) => <p class="qd-hint">{n()}</p>}</Show>
    <Show when={props.editing}>
      {(e) => (
        <SameEngineNote
          source={e()}
          onOpen={(n) => void openListed(n).then((v) => v && props.onOpen(v))}
        />
      )}
    </Show>
  </>
);

/** A source as the list gives it to the person, if it is listed to them. */
async function openListed(name: string): Promise<SourceView | undefined> {
  return (await sourcesApi.list()).find((v) => v.name === name);
}

/**
 * The source that already links a server, to open: shown only to whoever
 * may view it (it is listed to them).
 */
const OpenTaken: Component<{
  taken: ServerTaken | undefined;
  onOpen: (source: SourceView) => void;
}> = (props) => {
  const [listed] = createResource(() => props.taken?.source, openListed);
  return (
    <Show when={listed()}>
      {(v) => (
        <p>
          <button type="button" class="fk-btn fk-btn--sm" onClick={() => props.onOpen(v())}>
            {t("quality:sources.openTaken", { source: v().name })}
          </button>
        </p>
      )}
    </Show>
  );
};

const NameField: Component<{ name: string; onInput: (v: string) => void }> = (props) => (
  <label class="qd-field">
    <span>{t("quality:sources.name")} *</span>
    <input
      class="qd-mono"
      autocomplete="off"
      value={props.name}
      onInput={(e) => props.onInput(e.currentTarget.value.trim())}
    />
    <small classList={{ "qd-bad": !!props.name && !validName(props.name) }}>
      {t("quality:sources.nameHint")}
    </small>
  </label>
);

const Notices: Component<{ refusals: Refusal[]; failed?: string; lacking: string[] }> = (props) => (
  <>
    <Show when={props.lacking.length > 0}>
      <p class="qd-hint">
        {t("quality:sources.missing", { fields: props.lacking.map(fieldLabel).join(", ") })}
      </p>
    </Show>
    <For each={props.refusals}>{(r) => <p class="qd-error">{refusalText(r)}</p>}</For>
    <Show when={props.failed}>{(why) => <p class="qd-error">{why()}</p>}</Show>
  </>
);

/** A driver's fields, from the catalog; a secret shows empty, and says so when one is stored. */
const DriverFields: Component<{
  driver: Driver;
  values: Record<string, string>;
  stored: string[];
  onInput: (key: string, value: string) => void;
}> = (props) => (
  <For each={shownFields(props.driver)}>
    {(f) => (
      <Show
        when={f.kind !== "flag"}
        fallback={
          <FlagField
            field={f.key}
            on={props.values[f.key] === "true"}
            onInput={(on) => props.onInput(f.key, on ? "true" : "")}
          />
        }
      >
        <label class="qd-field">
          <span>{fieldLabel(f.key) + (f.required ? " *" : "")}</span>
          <input
            type={f.kind === "secret" && f.key !== "user" ? "password" : "text"}
            inputMode={f.kind === "port" ? "numeric" : undefined}
            autocomplete="off"
            placeholder={
              f.kind === "port" && props.driver.default_port
                ? String(props.driver.default_port)
                : ""
            }
            value={f.kind === "secret" ? "" : (props.values[f.key] ?? "")}
            onInput={(e) => props.onInput(f.key, e.currentTarget.value)}
          />
          <Show when={f.kind === "secret" && props.stored.includes(f.key)}>
            <small>{t("quality:sources.secretKept")}</small>
          </Show>
          <Show when={fieldHint(f.key)}>{(hint) => <small>{hint()}</small>}</Show>
        </label>
      </Show>
    )}
  </For>
);

/** A flag of the driver's, off unless set; off, it is left out of the body. */
const FlagField: Component<{ field: string; on: boolean; onInput: (on: boolean) => void }> = (
  props,
) => (
  <label class="qd-field">
    <span>
      <input
        type="checkbox"
        checked={props.on}
        onChange={(e) => props.onInput(e.currentTarget.checked)}
      />{" "}
      {fieldLabel(props.field)}
    </span>
    <Show when={fieldHint(props.field)}>{(hint) => <small>{hint()}</small>}</Show>
  </label>
);
