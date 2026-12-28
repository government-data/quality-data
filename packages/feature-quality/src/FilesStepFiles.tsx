import { createEffect, createResource, createSignal, For, Show, type Component } from "solid-js";
import { formatDateTime } from "@knime-orchestador/i18n";
import { BucketListing } from "./BucketListing";
import { Upload } from "./FilesDialog";
import { filesIn, folderTree, type Folder } from "./filesFlow";
import { sizeOf } from "./filesApi";
import { locationApi } from "./filesLocation";
import { startSet } from "./FilesStepSets";
import { askTab } from "./filesTabs";
import { t } from "./i18n";
import { MetadataAndChecks } from "./LayoutPreview";
import type { Rights } from "./SourceFilesPage";
import { setsApi, type Overview, type OverviewFile } from "./setsApi";

/** How quality learnt of a file: the lake's event, a listing or an upload. */
const SeenBy: Component<{ by?: string | null }> = (props) => (
  <Show when={props.by}>
    {(by) => (
      <small class="qd-pill" classList={{ "qd-pill--ok": by() === "event" }}>
        {t(`quality:flow.files.seenBy.${by()}`)}
      </small>
    )}
  </Show>
);

/** A file's pills: the set taking it (or none, or several) and its verdict. */
const FilePills: Component<{ f: OverviewFile }> = (props) => (
  <Show
    when={props.f.state !== "gone"}
    fallback={<small class="qd-pill qd-pill--warning">{t("quality:flow.files.gone")}</small>}
  >
    <SeenBy by={props.f.seen_by} />
    <Show
      when={props.f.sets.length}
      fallback={<small class="qd-pill qd-pill--warning">{t("quality:flow.files.noSet")}</small>}
    >
      <For each={props.f.sets}>{(s) => <small class="qd-pill qd-mono">{s}</small>}</For>
    </Show>
    <Show when={props.f.sets.length > 1}>
      <small class="qd-pill qd-pill--warning">{t("quality:flow.files.several")}</small>
    </Show>
    <For each={props.f.checks.filter((c) => c.state !== "matches")}>
      {(c) => (
        <Show
          when={c.state === "changed"}
          fallback={
            <small class="qd-pill" title={c.set}>
              {t(`quality:flow.files.verdict.${c.state}`)}
            </small>
          }
        >
          {/* A changed file is decided in its set: the Sets tab. */}
          <button
            type="button"
            class="qd-pill qd-pill--error qd-pill--link"
            title={`${c.set} · ${t("quality:flow.toSets")}`}
            onClick={() => askTab("conjuntos")}
          >
            {t(`quality:flow.files.verdict.${c.state}`)} →
          </button>
        </Show>
      )}
    </For>
  </Show>
);

/** A file's header metadata and control totals, as its newest conversion read them. */
const HeaderRead: Component<{ f: OverviewFile }> = (props) => {
  const failed = () => props.f.controls.filter((c) => !c.ok).length;
  return (
    <Show when={Object.keys(props.f.metadata).length > 0 || props.f.controls.length > 0}>
      <details class="qd-inline">
        <summary>
          <small class="qd-pill" classList={{ "qd-pill--error": failed() > 0 }}>
            {failed() > 0
              ? t("quality:files.layout.checksFailed", { count: failed() })
              : t("quality:files.layout.metadata")}
          </small>
        </summary>
        <MetadataAndChecks
          metadata={props.f.metadata}
          checks={props.f.controls}
          masked={props.f.masked}
        />
      </details>
    </Show>
  );
};

/** A folder of the tree, opened to show the files it holds directly. */
const FolderRow: Component<{
  folder: Folder;
  files: OverviewFile[];
  manages: boolean;
}> = (props) => {
  const own = () => filesIn(props.files, props.folder.path);
  const name = () => props.folder.path.split("/").at(-1) || t("quality:flow.files.top");
  return (
    <details class="qd-flow-folder">
      <summary style={{ "padding-left": `calc(${props.folder.depth * 1.2}rem + var(--space-2))` }}>
        <span class="qd-mono">{name()}/</span>{" "}
        <small class="qd-hint">
          {t("quality:flow.files.count", { count: props.folder.files })}
          <Show when={props.folder.unmatched}>
            {" · "}
            {t("quality:flow.files.countNoSet", { count: props.folder.unmatched })}
          </Show>
          <Show when={props.folder.changed}>
            {" · "}
            {t("quality:flow.files.countChanged", { count: props.folder.changed })}
          </Show>
        </small>
      </summary>
      <ul class="qd-flow-files">
        <For each={own()} fallback={<li class="qd-hint">{t("quality:flow.files.inSub")}</li>}>
          {(f) => (
            <li>
              <span class="qd-mono qd-wrap">{f.name.split("/").at(-1)}</span>{" "}
              <small class="qd-hint">
                {sizeOf(f.size)} · {formatDateTime(f.landed_at)}
              </small>{" "}
              <FilePills f={f} /> <HeaderRead f={f} />{" "}
              <Show when={props.manages && f.state === "current" && f.sets.length === 0}>
                <button
                  type="button"
                  class="fk-btn fk-btn--sm"
                  onClick={() => startSet({ folder: f.folder, name: f.name })}
                >
                  {t("quality:flow.files.newSet")}
                </button>
              </Show>
            </li>
          )}
        </For>
      </ul>
    </details>
  );
};

/**
 * Step 2, the files (decision 0114, amendment of 2026-12-24): listed by
 * themselves (a bucket's newest listing and its skipped files with why;
 * a landing source's upload), shown as a tree of folders with how many
 * files each holds, how many no set takes and how many changed.
 */
export const FilesStepFiles: Component<{
  o: Overview;
  source: string;
  rights: Rights;
  again: () => void;
}> = (props) => {
  const [where, { refetch }] = createResource(
    () => [props.source, props.o.last?.listed_at ?? "", String(props.o.data_bucket)] as const,
    ([s]) => locationApi.listing(s),
  );
  // Never listed (or the bucket marked since the page opened): listed
  // now, once, as soon as the person's rights are known.
  let asked = false;
  createEffect(() => {
    const l = where();
    if (asked || !l || l.uploads || l.last || l.waiting || !props.rights.manages) return;
    asked = true;
    void locationApi
      .listNow(props.source)
      .catch(() => undefined)
      .then(() => {
        void refetch();
        props.again();
      });
  });
  const [checking, setChecking] = createSignal(false);
  const check = async () => {
    setChecking(true);
    try {
      await setsApi.check(props.source);
    } finally {
      setChecking(false);
      props.again();
    }
  };
  const tree = () => folderTree(props.o.files);
  return (
    <>
      <Show when={!props.o.uploads && where()}>
        {(l) => (
          <BucketListing
            source={props.source}
            listing={l()}
            manages={props.rights.manages}
            onListed={() => {
              void refetch();
              props.again();
            }}
          />
        )}
      </Show>
      <Show when={props.o.uploads && props.rights.lands}>
        <Upload source={props.source} onLanded={props.again} />
      </Show>
      <Show when={tree().length} fallback={<p class="qd-hint">{t("quality:files.none")}</p>}>
        <div class="qd-flow-tree">
          <For each={tree().filter((f) => f.path !== "")}>
            {(f) => <FolderRow folder={f} files={props.o.files} manages={props.rights.manages} />}
          </For>
          <Show when={filesIn(props.o.files, "").length}>
            <FolderRow folder={tree()[0]!} files={props.o.files} manages={props.rights.manages} />
          </Show>
        </div>
      </Show>
      <Show when={props.o.unchecked > 0 && props.rights.manages}>
        <p class="qd-hint">
          {t("quality:flow.files.unchecked", { count: props.o.unchecked })}{" "}
          <button
            type="button"
            class="fk-btn fk-btn--sm"
            disabled={checking()}
            onClick={() => void check()}
          >
            {t("quality:flow.files.check")}
          </button>
        </p>
      </Show>
    </>
  );
};
