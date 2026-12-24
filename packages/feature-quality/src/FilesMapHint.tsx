import { createEffect, createResource, createSignal, For, Show, type Component } from "solid-js";
import { filesApi, filesToConfirm } from "./filesApi";
import { failureOf, failureText, lastLines, locationApi, whereText } from "./filesLocation";
import { t } from "./i18n";
import { LoadFailed } from "./Notify";

/** How many files to confirm are named; the rest counted. */
const SHOWN = 8;

/** A file whose layout the person asks to detect. */
export interface ToDetect {
  folder: string;
  name: string;
}

/** The files no layout reads yet: the first named, each with _Detect layout_ for who may. */
const ToConfirm: Component<{
  files: ToDetect[];
  manages: boolean;
  onDetect: (f: ToDetect) => void;
}> = (props) => (
  <>
    <p class="qd-hint">
      {props.manages
        ? t("quality:mapTables.files.toConfirm", { count: props.files.length })
        : t("quality:files.treeEmptyAsk")}
    </p>
    <ul class="qd-run-list">
      <For each={props.files.slice(0, SHOWN)}>
        {(f) => (
          <li>
            <span class="qd-mono qd-wrap">{f.name}</span>{" "}
            <Show when={props.manages}>
              <button
                type="button"
                class="fk-btn fk-btn--sm"
                onClick={() => props.onDetect({ folder: f.folder, name: f.name })}
              >
                {t("quality:files.detect")}
              </button>
            </Show>
          </li>
        )}
      </For>
      <Show when={props.files.length > SHOWN}>
        <li class="qd-hint">
          {t("quality:mapTables.files.more", { n: props.files.length - SHOWN })}
        </li>
      </Show>
    </ul>
  </>
);

/**
 * Why a files source has no tables to map, in the map dialog (decision
 * 0114): its tables are its series with a confirmed layout. Says where it
 * reads from and what its newest listing found (never listed, nothing under
 * the prefix, objects left out and why); a bucket never listed is listed at
 * once for who manages sources. The files no layout reads yet are named,
 * each with _Detect layout_, which opens _Files and layouts_ on it.
 */
export const FilesMapHint: Component<{
  source: string;
  manages: boolean;
  onOpenFiles: (detect?: ToDetect) => void;
}> = (props) => {
  const [where, { refetch: relist }] = createResource(() => locationApi.listing(props.source));
  const [files, { refetch }] = createResource(() => filesApi.list(props.source));
  const [layouts] = createResource(() => filesApi.layouts(props.source));
  const [busy, setBusy] = createSignal(false);
  const [failed, setFailed] = createSignal<string>();
  const inBucket = () => where()?.uploads === false;
  const listNow = async () => {
    setBusy(true);
    setFailed(undefined);
    try {
      await locationApi.listNow(props.source);
      void relist();
      void refetch();
    } catch (e) {
      setFailed(failureText(failureOf(e)));
    } finally {
      setBusy(false);
    }
  };
  // A bucket never listed: listed now, once, for who may.
  let asked = false;
  createEffect(() => {
    const w = where();
    if (w && !asked && props.manages && w.uploads === false && !w.last && !w.waiting) {
      asked = true;
      void listNow();
    }
  });
  const toConfirm = () => filesToConfirm(files() ?? [], layouts() ?? []);
  return (
    <section class="qd-files-bucket">
      <p>{t("quality:mapTables.files.why", { source: props.source })}</p>
      <LoadFailed when={where.error || files.error || layouts.error} />
      <Show when={inBucket() && where()}>
        {(w) => (
          <>
            <Show when={whereText(w())}>{(text) => <p class="qd-hint">{text()}</p>}</Show>
            <Show when={w().waiting}>
              <p class="qd-files-warning">
                {t("quality:files.bucket.waiting", { bucket: w().bucket ?? "" })}
              </p>
            </Show>
            <Show
              when={!busy()}
              fallback={<p class="qd-hint">{t("quality:files.bucket.listing")}</p>}
            >
              <For each={lastLines(w().last, w())}>{(line) => <p class="qd-hint">{line}</p>}</For>
            </Show>
          </>
        )}
      </Show>
      <Show when={failed()}>{(why) => <p class="qd-error">{why()}</p>}</Show>
      <Show when={files() && layouts() && !busy()}>
        <Show
          when={toConfirm().length}
          fallback={
            <Show when={!inBucket() && where()}>
              <p class="qd-hint">{t("quality:mapTables.files.noFiles")}</p>
            </Show>
          }
        >
          <ToConfirm files={toConfirm()} manages={props.manages} onDetect={props.onOpenFiles} />
        </Show>
      </Show>
      <div class="qd-actions">
        <Show when={props.manages && inBucket()}>
          <button
            type="button"
            class="fk-btn fk-btn--sm"
            disabled={busy()}
            onClick={() => void listNow()}
          >
            {busy() ? t("quality:files.bucket.listing") : t("quality:files.bucket.listNow")}
          </button>
        </Show>
        <button type="button" class="fk-btn fk-btn--sm" onClick={() => props.onOpenFiles()}>
          {t("quality:mapTables.files.open")}
        </button>
      </div>
    </section>
  );
};
