import { createSignal, onCleanup, Show, type Component } from "solid-js";
import { Modal } from "@knime-orchestador/feature-kit/ui";
import { deleteApi, may, QualityError } from "./api";
import { knownMe, listingsChanged, mappingsChanged } from "./explorerCache";
import { t } from "./i18n";
import { DatasetDelete } from "./DatasetDelete";
import { notify, warn } from "./Notify";
import type { MenuItem } from "./TreeMenu";

/**
 * What is to be deleted: a dataset, a lake table no dataset reads, or a
 * lake namespace with its `tables`.
 */
export type Deleting =
  | { dataset: string }
  | { namespace: string; table: string }
  | { namespace: string; tables: number };

type LakeDeleting = Exclude<Deleting, { dataset: string }>;

/** Its name, as it is typed to confirm: `namespace.table`, or the namespace's. */
const nameOf = (d: LakeDeleting) => ("table" in d ? `${d.namespace}.${d.table}` : d.namespace);

/** What the dialog says goes. */
const whatGoes = (d: LakeDeleting) =>
  "table" in d ? t("quality:delete.table") : t("quality:delete.namespace", { count: d.tables });

const [deleting, setDeleting] = createSignal<{ what: Deleting; onDone?: () => void }>();

/**
 * Whether the person may delete `what`: a dataset by whoever manages
 * datasets and approves rules (its rules leave `main`, decision 0113); a
 * lake table by whoever manages datasets (decision 0055).
 */
export function mayDeleteIt(what: Deleting): boolean {
  const me = knownMe();
  return (
    may(me, "quality:ManageDatasets") && (!("dataset" in what) || may(me, "quality:ApproveRules"))
  );
}

/** Opens the dialog for `what`; `onDone` once it is deleted. */
export function openDelete(what: Deleting, onDone?: () => void): void {
  setDeleting({ what, onDone });
}

/** _Delete_ in a row's menu (_Delete table_ for a dataset), for whoever may. */
export function deleteMenu(what: Deleting | undefined): MenuItem[] {
  if (!what || !mayDeleteIt(what)) return [];
  const label = "dataset" in what ? t("quality:delete.datasetAction") : t("quality:delete.action");
  return [{ label, run: () => openDelete(what) }];
}

/** The refusal's text key, by its status and word. */
function refusal(err: unknown): string {
  const body =
    err instanceof QualityError ? (err.body as { error?: string } | undefined) : undefined;
  const known = ["running", "in_use", "confirm", "forbidden", "not_found", "platform"];
  return body?.error && known.includes(body.error)
    ? `quality:delete.refused.${body.error}`
    : "quality:delete.refused.other";
}

/**
 * Deleting a lake table or namespace (decision 0055): what goes said, its
 * name typed again; _Delete_ only when it matches. A dataset has its own
 * dialog ([`DatasetDelete`], decision 0113).
 */
const DeleteDialog: Component<{ what: LakeDeleting; onClose: () => void }> = (props) => {
  const [typed, setTyped] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const name = () => nameOf(props.what);
  const run = async () => {
    setBusy(true);
    try {
      const w = props.what;
      if ("table" in w) await deleteApi.lakeTable(w.namespace, w.table, typed());
      else await deleteApi.lakeNamespace(w.namespace, typed());
      notify(t("quality:delete.done", { name: name() }));
      mappingsChanged();
      listingsChanged();
      props.onClose();
    } catch (err) {
      warn(t(refusal(err), { name: name() }));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal open title={t("quality:delete.title")} onClose={props.onClose}>
      <form
        class="qd-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (typed() === name()) void run();
        }}
      >
        <p>
          <code class="qd-delete-name">{name()}</code>
        </p>
        <p>{whatGoes(props.what)}</p>
        <p class="qd-error">{t("quality:delete.undone")}</p>
        <label class="qd-field">
          <span>
            {t("quality:delete.type")} <code class="qd-delete-name">{name()}</code>
          </span>
          <input
            class="qd-mono"
            autocomplete="off"
            spellcheck={false}
            value={typed()}
            onInput={(e) => setTyped(e.currentTarget.value)}
          />
        </label>
        <div class="qd-actions">
          <button type="button" class="fk-btn" onClick={props.onClose}>
            {t("quality:common.cancel")}
          </button>
          <button
            type="submit"
            class="fk-btn fk-btn--danger"
            disabled={busy() || typed() !== name()}
          >
            {t("quality:delete.confirm")}
          </button>
        </div>
      </form>
    </Modal>
  );
};

/** The hosts mounted, in order: only the first shows the dialog. */
const [hosts, setHosts] = createSignal<symbol[]>([]);

/**
 * The dialog opened by a row's menu or a page's button, once, outside the
 * tree. A page may mount it beside the explorer's: the first one mounted
 * shows it, so the dialog never opens twice.
 */
export const DeleteHost: Component = () => {
  const me = Symbol("delete-host");
  setHosts((all) => [...all, me]);
  onCleanup(() => setHosts((all) => all.filter((h) => h !== me)));
  return <Show when={hosts()[0] === me}>{<DeleteShown />}</Show>;
};

const DeleteShown: Component = () => (
  <Show when={deleting()} keyed>
    {(d) => {
      const close = () => setDeleting(undefined);
      const w = d.what;
      return "dataset" in w ? (
        <DatasetDelete dataset={w.dataset} onClose={close} onDone={d.onDone} />
      ) : (
        <DeleteDialog what={w} onClose={close} />
      );
    }}
  </Show>
);
