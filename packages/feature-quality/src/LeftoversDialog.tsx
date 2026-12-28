import { createResource, createSignal, For, Show, type Component } from "solid-js";
import { Modal } from "@knime-orchestador/feature-kit/ui";
import { lakeApi, QualityError, type BucketLeftovers } from "./api";
import { LAKE_SETTINGS } from "./BucketHelp";
import { listingsChanged } from "./explorerCache";
import { t } from "./i18n";
import { notify, warn } from "./Notify";

/** The refusal's text key, by its word. */
function refusal(err: unknown): string {
  const body =
    err instanceof QualityError ? (err.body as { error?: string } | undefined) : undefined;
  const known = ["confirm", "dataset_removing", "forbidden", "not_found", "not_layers"];
  return body?.error && known.includes(body.error)
    ? `quality:leftovers.refused.${body.error}`
    : "quality:leftovers.refused.other";
}

/** How many tables a bucket's leftovers hold. */
const tablesOf = (b: BucketLeftovers) => b.leftovers.reduce((n, l) => n + l.tables.length, 0);

/** A bucket: its datasets, its leftovers and, for those, their deletion typed again. */
const BucketCard: Component<{ b: BucketLeftovers; onDeleted: () => void }> = (props) => {
  const [typed, setTyped] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const run = async () => {
    setBusy(true);
    try {
      const r = await lakeApi.deleteLeftovers(props.b.bucket, typed());
      notify(
        t(r.gold_pending ? "quality:leftovers.doneGold" : "quality:leftovers.done", {
          bucket: props.b.bucket,
          count: r.dropped.length,
        }),
      );
      listingsChanged();
      setTyped("");
      props.onDeleted();
    } catch (err) {
      warn(t(refusal(err), { bucket: props.b.bucket }));
    } finally {
      setBusy(false);
    }
  };
  return (
    <fieldset class="qd-fieldset">
      <legend class="qd-mono">{props.b.bucket}</legend>
      <p class="qd-hint">
        {props.b.datasets.length
          ? t("quality:leftovers.datasets", { names: props.b.datasets.join(", ") })
          : t("quality:leftovers.noDatasets")}
      </p>
      <Show when={props.b.gold_pending}>
        <p class="qd-hint">{t("quality:leftovers.goldPending")}</p>
      </Show>
      <Show when={props.b.retired && !props.b.gold_pending && !props.b.leftovers.length}>
        <p class="qd-hint">
          {t("quality:leftovers.unmark")}{" "}
          <a href={LAKE_SETTINGS} target="_top">
            {t("quality:leftovers.settings")}
          </a>
        </p>
      </Show>
      <Show
        when={props.b.leftovers.length && !props.b.gold_pending}
        fallback={
          <Show when={!props.b.retired}>
            <p class="qd-hint">{t("quality:leftovers.none")}</p>
          </Show>
        }
      >
        <ul class="qd-list">
          <For each={props.b.leftovers}>
            {(l) => (
              <li>
                <code>{l.namespace}</code>: {l.tables.join(", ")}
              </li>
            )}
          </For>
        </ul>
        <p>{t("quality:leftovers.goes", { count: tablesOf(props.b) })}</p>
        <Show when={!props.b.datasets.length}>
          <p class="qd-hint">{t("quality:leftovers.gold")}</p>
        </Show>
        <p class="qd-error">{t("quality:delete.undone")}</p>
        <form
          class="qd-form"
          onSubmit={(e) => {
            e.preventDefault();
            if (typed() === props.b.bucket) void run();
          }}
        >
          <label class="qd-field">
            <span>
              {t("quality:delete.type")} <code class="qd-delete-name">{props.b.bucket}</code>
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
            <button
              type="submit"
              class="fk-btn fk-btn--danger"
              disabled={busy() || typed() !== props.b.bucket}
            >
              {t("quality:leftovers.delete")}
            </button>
          </div>
        </form>
      </Show>
    </fieldset>
  );
};

/**
 * The layers buckets' leftovers (decision 0114, layers per bucket): the
 * layer tables no dataset owns in each bucket, deleted by an administrator
 * with the bucket's name typed again, so the core may unmark it
 * (Settings → Lake). Gold, when no dataset lives there, goes once gold's
 * install left the bucket out (minutes).
 */
export const LeftoversDialog: Component<{ onClose: () => void }> = (props) => {
  const [data, { refetch }] = createResource(() => lakeApi.leftovers());
  return (
    <Modal open title={t("quality:leftovers.title")} onClose={props.onClose}>
      <div class="qd-form">
        <p class="qd-hint">{t("quality:leftovers.intro")}</p>
        <Show when={data.error}>
          <p class="qd-error">{t("quality:leftovers.refused.other", { bucket: "" })}</p>
        </Show>
        <Show when={data()}>
          {(d) => (
            <Show
              when={d().buckets.length}
              fallback={<p class="qd-hint">{t("quality:leftovers.noBuckets")}</p>}
            >
              <For each={d().buckets}>{(b) => <BucketCard b={b} onDeleted={refetch} />}</For>
            </Show>
          )}
        </Show>
        <div class="qd-actions">
          <button type="button" class="fk-btn" onClick={props.onClose}>
            {t("quality:common.close")}
          </button>
        </div>
      </div>
    </Modal>
  );
};
