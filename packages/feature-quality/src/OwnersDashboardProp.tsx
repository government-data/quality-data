import { createEffect, createSignal, For, Show, type Component } from "solid-js";
import { toast } from "@knime-orchestador/feature-kit/ui";
import { QualityError } from "./api";
import { ownersDashboard } from "./biLink";
import { t } from "./i18n";
import { ownersDashboardApi, percent, type OwnersDashboard } from "./ownersDashboardApi";
import { notRegistered } from "./mapForm/refusal";
import { Prop, PropsTable } from "./PropsTable";

/** Why the link was not saved, in words. */
function refusal(err: unknown): string {
  const body =
    err instanceof QualityError ? (err.body as Record<string, string> | undefined) : undefined;
  const known = [
    "no_directory",
    "directory",
    "self",
    "field",
    "owner_role",
    "globals",
    "references",
    "reference",
  ];
  if (body?.error === "owners_field_not_registered")
    return notRegistered(body as Parameters<typeof notRegistered>[0]);
  if (body?.error && known.includes(body.error))
    return t(`quality:ownersDashboard.refused.${body.error}`);
  if (body?.error === "lint") return t("quality:ownersDashboard.refused.lint");
  return t("quality:common.saveError");
}

/**
 * The link as a properties table: linked or not, the directory and its key,
 * the field (chosen here by whoever may edit) and how many records match.
 */
/** What the editor chose: the field and, with several, the reference. */
interface Choice {
  field: string;
  reference: string;
  onField: (field: string) => void;
  onReference: (reference: string) => void;
}

/**
 * The field (and, when the global rules read the directory through several
 * references, which one): empty until chosen, unless the rules already
 * join a field to the directory, which then comes chosen and says why.
 */
const ChoiceRows: Component<{ info: OwnersDashboard; c: Choice }> = (props) => {
  // The join that proposed the field: the chosen reference's, else the rules' one.
  const joined = () =>
    props.info.joins.find((j) => j.reference === props.c.reference) ?? props.info.joined;
  return (
    <>
      <Show when={props.info.references.length > 1}>
        <Prop name={t("quality:ownersDashboard.reference")}>
          <select
            aria-label={t("quality:ownersDashboard.reference")}
            value={props.c.reference}
            onChange={(e) => props.c.onReference(e.currentTarget.value)}
          >
            <option value="" disabled>
              {t("quality:ownersDashboard.chooseReference")}
            </option>
            <For each={props.info.references}>{(r) => <option value={r}>{r}</option>}</For>
          </select>
        </Prop>
      </Show>
      <Prop name={t("quality:ownersDashboard.field")}>
        <select
          aria-label={t("quality:ownersDashboard.field")}
          value={props.c.field}
          onChange={(e) => props.c.onField(e.currentTarget.value)}
        >
          <option value="" disabled>
            {t("quality:ownersDashboard.chooseField")}
          </option>
          <For each={props.info.fields}>{(f) => <option value={f}>{f}</option>}</For>
        </select>
        <Show when={!props.info.link && joined()?.field === props.c.field && joined()}>
          {(j) => (
            <small class="qd-hint qd-owners-why">
              {t("quality:ownersDashboard.joinedWhy", { rule: j().rule, reference: j().reference })}
            </small>
          )}
        </Show>
      </Prop>
    </>
  );
};

/**
 * The join as a pair: the table's field → the directory's key, with the
 * reference that reads it. The field is the link's, else the one chosen
 * (`?` until chosen).
 */
const JoinRow: Component<{ dataset: string; info: OwnersDashboard; c: Choice }> = (props) => {
  const link = () => props.info.link;
  const directory = () => link()?.directory ?? props.info.directory?.dataset;
  const key = () => link()?.key ?? props.info.directory?.key;
  const field = () => link()?.field ?? props.c.field;
  const reference = () =>
    link()?.reference ??
    (props.c.reference ||
      (props.info.references.length === 1 ? props.info.references[0] : undefined));
  return (
    <Show when={directory()}>
      {(d) => (
        <Prop name={t("quality:ownersDashboard.join")}>
          <span class="qd-join">
            <span class="qd-mono" classList={{ "qd-hint": !field() }}>
              {`${props.dataset}.${field() || "?"}`}
            </span>
            <span class="qd-join-arrow" role="img" aria-label={t("quality:relations.joinsTo")}>
              →
            </span>
            <span class="qd-mono">{`${d()}.${key() ?? "?"}`}</span>
          </span>
          <Show when={reference()}>
            {(r) => (
              <small class="qd-hint qd-join-note">
                {t("quality:relations.reference")} <span class="qd-mono">{r()}</span>
              </small>
            )}
          </Show>
        </Prop>
      )}
    </Show>
  );
};

const LinkTable: Component<{
  dataset: string;
  info: OwnersDashboard;
  editable: boolean;
  c: Choice;
}> = (props) => {
  const link = () => props.info.link;
  return (
    <PropsTable label={t("quality:ownersDashboard.title")}>
      <Prop name={t("quality:ownersDashboard.state")}>
        <Show
          when={link()}
          fallback={<span class="qd-hint">{t("quality:ownersDashboard.unlinked")}</span>}
        >
          <strong>{t("quality:ownersDashboard.linked")}</strong>
          <Show when={link()?.legacy}>
            <small class="qd-hint"> · {t("quality:ownersDashboard.legacy")}</small>
          </Show>
        </Show>
      </Prop>
      <JoinRow dataset={props.dataset} info={props.info} c={props.c} />
      <Show
        when={props.editable}
        fallback={
          <Show when={link()}>
            {(l) => (
              <Prop name={t("quality:ownersDashboard.field")}>
                <span class="qd-mono">{l().field}</span>
              </Prop>
            )}
          </Show>
        }
      >
        <ChoiceRows info={props.info} c={props.c} />
      </Show>
      <Show when={link() && props.info.matched}>
        {(m) => (
          <Prop name={t("quality:ownersDashboard.matchedLabel")}>
            {t("quality:ownersDashboard.matched", { percent: percent(m().percent), cut: m().cut })}
          </Prop>
        )}
      </Show>
    </PropsTable>
  );
};

/**
 * The editor's choice, never an arbitrary field: the link's, else the one
 * the rules join, else none; read again with the link. Choosing a
 * reference proposes the field its rules join to it, unless one was chosen
 * by hand.
 */
function chooser(info: () => OwnersDashboard): Choice {
  const [field, setField] = createSignal("");
  const [reference, setReference] = createSignal("");
  createEffect(() => {
    const i = info();
    setField(i.link?.field ?? i.joined?.field ?? "");
    const only = i.references.length === 1 ? i.references[0] : "";
    setReference(i.link?.reference ?? i.joined?.reference ?? only);
  });
  const joinOf = (r: string) => info().joins.find((j) => j.reference === r)?.field;
  return {
    get field() {
      return field();
    },
    get reference() {
      return reference();
    },
    onField: setField,
    onReference: (r: string) => {
      const was = joinOf(reference());
      setReference(r);
      const proposed = joinOf(r);
      if (proposed && (!field() || field() === was)) setField(proposed);
    },
  };
}

/**
 * A table's link to the owners' dashboard (decision 0112, ruling 10): which
 * of its text fields holds the code of the owners' directory. Written on
 * its global rules as a draft; whoever may approve rules approves it at
 * once. Read-only for whoever may not edit rules. Its page reads the link
 * (and leaves this out on a refusal) and reads it again once changed.
 */
export const OwnersDashboardProp: Component<{
  dataset: string;
  /** The link as read. */
  info: OwnersDashboard;
  /** Read it again: it was saved or removed. */
  onChanged: () => void;
  /** May edit the table's rules (`quality:EditRules`). */
  edits?: boolean;
  /** May approve them (`quality:ApproveRules` and `quality:ManageDatasets`). */
  approves?: boolean;
  /** The BI module's id, for the dashboard's link. */
  bi?: string;
}> = (props) => {
  const info = () => props.info;
  const [busy, setBusy] = createSignal(false);
  const choice = chooser(info);
  const field = () => choice.field;
  const reference = () => choice.reference;
  const several = () => info().references.length > 1;
  const directory = () => info()?.directory;
  const editable = () => !!props.edits && !!directory() && !info()?.is_directory;
  const save = async (
    link: { directory: string; field: string; reference?: string | null } | null,
  ) => {
    setBusy(true);
    try {
      const out = await ownersDashboardApi.change(props.dataset, link, !!props.approves);
      toast(
        "info",
        t(out.approved ? "quality:ownersDashboard.applied" : "quality:ownersDashboard.drafted"),
      );
      props.onChanged();
    } catch (err) {
      toast("error", refusal(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Show when={info()}>
      {(i) => (
        <section class="qd-owners-dashboard">
          <LinkTable dataset={props.dataset} info={i()} editable={editable()} c={choice} />
          <Show when={editable()}>
            <div class="qd-owners-row">
              <Show when={i().link && !i().link!.legacy}>
                <button
                  type="button"
                  class="fk-btn fk-btn--sm"
                  disabled={busy()}
                  onClick={() => void save(null)}
                >
                  {t("quality:ownersDashboard.unlink")}
                </button>
              </Show>
              <button
                type="button"
                class="fk-btn fk-btn--sm fk-btn--primary"
                disabled={busy() || !field() || (several() && !reference()) || i().link?.legacy}
                onClick={() =>
                  void save({
                    directory: directory()!.dataset,
                    field: field(),
                    reference: several() ? reference() : null,
                  })
                }
              >
                {t("quality:ownersDashboard.save")}
              </button>
            </div>
          </Show>
          <Show when={i().link && props.bi}>
            <p>
              <a class="qd-link" href={ownersDashboard(props.bi)}>
                {t("quality:ownersDashboard.open")}
              </a>
            </p>
          </Show>
          <p class="qd-hint">{t("quality:ownersDashboard.explain")}</p>
          <Show when={!directory()}>
            <p class="qd-hint">{t("quality:ownersDashboard.noDirectory")}</p>
          </Show>
          <Show when={i().is_directory}>
            <p class="qd-hint">{t("quality:ownersDashboard.isDirectory")}</p>
          </Show>
          <Show when={directory() && !i().is_directory && i().code_fields.length === 0}>
            <p class="qd-hint">{t("quality:ownersDashboard.noCodeFields")}</p>
          </Show>
          <For each={i().problems}>
            {(p) => <p class="qd-hint">{t(`quality:ownersDashboard.problem.${p}`)}</p>}
          </For>
        </section>
      )}
    </Show>
  );
};
