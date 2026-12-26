import { createResource, createSignal, For, Show, type Component } from "solid-js";
import { Modal } from "@knime-orchestador/feature-kit/ui";
import { formatDateTime } from "@knime-orchestador/i18n";
import {
  byWhom,
  filesApi,
  acceptedOf,
  acceptedText,
  formatOf,
  inSomeSeries,
  sizeOf,
  validName,
  type Detected,
  type LandedFile,
  type SavedLayout,
} from "./filesApi";
import { listingsChanged } from "./explorerCache";
import { BucketListing } from "./BucketListing";
import { locationApi } from "./filesLocation";
import { LayoutEditor } from "./LayoutEditor";
import { t } from "./i18n";
import { refusedWith } from "./reason";
import { LoadFailed } from "./Notify";

/** The files source whose files are shown, and what the person may do there. */
const [shown, setShown] = createSignal<{
  source: string;
  lands: boolean;
  manages: boolean;
  /** A file whose layout is detected as soon as the dialog opens. */
  detect?: { folder: string; name: string };
}>();

/** Opens a files source's files (its menu's _Files and layouts_), a file's layout detected at once. */
export const openFiles = (
  source: string,
  lands: boolean,
  manages: boolean,
  detect?: { folder: string; name: string },
) => setShown({ source, lands, manages, detect });

/** A refusal as the dialog says it; a format refused, named. */
function refusalText(e: unknown): string {
  const format = formatOf(e);
  const named = format
    ? t(`quality:files.formats.${format}`, { defaultValue: format })
    : t("quality:files.formats.binary");
  return refusedWith("quality:files.refused", e, {
    format: named,
    accepted: acceptedText(acceptedOf(e)),
  });
}

/** A file to land: its folder, the file, whether it replaces other content under its name. */
export const Upload: Component<{ source: string; onLanded: () => void }> = (props) => {
  const [folder, setFolder] = createSignal("entregas");
  const [file, setFile] = createSignal<File>();
  const [replace, setReplace] = createSignal(false);
  const [said, setSaid] = createSignal<{ ok: boolean; text: string }>();
  const land = async () => {
    const f = file();
    if (!f) return;
    setSaid(undefined);
    try {
      const out = await filesApi.land(props.source, folder(), f, replace());
      setSaid({ ok: true, text: t(`quality:files.outcome.${out.outcome}`, { name: out.name }) });
      props.onLanded();
    } catch (e) {
      setSaid({ ok: false, text: refusalText(e) });
    }
  };
  return (
    <form
      class="qd-files-row"
      onSubmit={(e) => {
        e.preventDefault();
        void land();
      }}
    >
      <label>
        {t("quality:files.folder")}{" "}
        <input value={folder()} onInput={(e) => setFolder(e.currentTarget.value)} required />
      </label>{" "}
      <input
        type="file"
        aria-label={t("quality:files.file")}
        onChange={(e) => setFile(e.currentTarget.files?.[0])}
      />{" "}
      <label>
        <input
          type="checkbox"
          checked={replace()}
          onChange={(e) => setReplace(e.currentTarget.checked)}
        />{" "}
        {t("quality:files.replace")}
      </label>{" "}
      <button
        type="submit"
        class="fk-btn fk-btn--sm fk-btn--primary"
        disabled={!file() || !validName(folder())}
      >
        {t("quality:files.land")}
      </button>
      <Show when={said()}>{(s) => <p class={s().ok ? "qd-hint" : "qd-error"}>{s().text}</p>}</Show>
    </form>
  );
};

/** The landed files, newest first; a current one's layout guessed on demand. */
const Landed: Component<{
  files: LandedFile[];
  layouts: SavedLayout[];
  manages: boolean;
  onDetect: (f: LandedFile) => void;
}> = (props) => (
  <div class="qd-scroll">
    <table class="qd-table qd-files-table">
      <thead>
        <tr>
          <th>{t("quality:files.folder")}</th>
          <th>{t("quality:files.name")}</th>
          <th>{t("quality:files.size")}</th>
          <th>{t("quality:files.landedAt")}</th>
          <th />
        </tr>
      </thead>
      <tbody>
        <For
          each={props.files}
          fallback={
            <tr>
              <td colSpan={5} class="qd-hint">
                {t("quality:files.none")}
              </td>
            </tr>
          }
        >
          {(f) => (
            <tr classList={{ "qd-muted": f.state !== "current" }}>
              <td class="qd-mono">{f.folder}</td>
              <td class="qd-wrap qd-files-name">
                {f.name}{" "}
                <Show when={f.state !== "current"}>
                  <small class="qd-pill">
                    {f.state === "gone" ? t("quality:files.gone") : t("quality:files.replaced")}
                  </small>
                </Show>
                <Show when={f.state === "current" && !inSomeSeries(f, props.layouts)}>
                  <small class="qd-pill" title={t("quality:files.unmatchedHint")}>
                    {t("quality:files.unmatched")}
                  </small>
                </Show>
              </td>
              <td class="fk-num">{sizeOf(f.size)}</td>
              <td class="qd-wrap">
                {formatDateTime(f.landed_at)}
                {(() => {
                  const b = byWhom(f.landed_by_email, f.service_account, f.origin);
                  const by = t(`quality:files.${b.key}`, { who: b.who });
                  return (
                    <small class="qd-hint qd-files-by" title={by}>
                      {by}
                    </small>
                  );
                })()}
              </td>
              <td>
                <Show when={props.manages && f.state === "current"}>
                  <button type="button" class="fk-btn fk-btn--sm" onClick={() => props.onDetect(f)}>
                    {t("quality:files.detect")}
                  </button>
                </Show>
              </td>
            </tr>
          )}
        </For>
      </tbody>
    </table>
  </div>
);

/**
 * A files source's files and layouts (decision 0114, points 4 and 7): who
 * may land files lands them; who manages sources has a landed file's
 * layout guessed, corrects and saves it as a part (its table then listed
 * in the tree, mapped like any table). The saved layouts are listed.
 */
export const FilesHost: Component = () => (
  <Show when={shown()} keyed>
    {(s) => {
      const [files, { refetch }] = createResource(() => filesApi.list(s.source));
      const [layouts, { refetch: again }] = createResource(() => filesApi.layouts(s.source));
      const [where, { refetch: relist }] = createResource(() => locationApi.listing(s.source));
      const inBucket = () => where()?.uploads === false;
      const [guess, setGuess] = createSignal<{
        file: { folder: string; name: string };
        detected: Detected;
      }>();
      const [refused, setRefused] = createSignal<string>();
      const detect = async (f: { folder: string; name: string }) => {
        setRefused(undefined);
        try {
          setGuess({ file: f, detected: await filesApi.detect(s.source, f.folder, f.name) });
        } catch (e) {
          setRefused(refusalText(e));
        }
      };
      if (s.manages && s.detect) void detect(s.detect);
      return (
        <Modal
          open
          size="wide"
          title={t("quality:files.title", { source: s.source })}
          onClose={() => setShown(undefined)}
        >
          <Show when={s.lands && where() && !inBucket()}>
            <Upload source={s.source} onLanded={() => void refetch()} />
          </Show>
          <Show when={inBucket() && where()}>
            {(l) => (
              <BucketListing
                source={s.source}
                listing={l()}
                manages={s.manages}
                onListed={() => {
                  void relist();
                  void refetch();
                }}
              />
            )}
          </Show>
          <LoadFailed when={files.error || layouts.error} />
          <Show when={(files() ?? []).length > 0 && layouts() && layouts()!.length === 0}>
            <p class="qd-hint">{t("quality:files.noSeries")}</p>
          </Show>
          <Landed
            files={files() ?? []}
            layouts={layouts() ?? []}
            manages={s.manages}
            onDetect={(f) => void detect(f)}
          />
          <Show when={refused()}>{(text) => <p class="qd-error">{text()}</p>}</Show>
          <Show when={guess()} keyed>
            {(g) => (
              <LayoutEditor
                source={s.source}
                folder={g.file.folder}
                file={g.file.name}
                guess={g.detected}
                onSaved={() => {
                  setGuess(undefined);
                  void again();
                  listingsChanged();
                }}
              />
            )}
          </Show>
          <h3>{t("quality:files.layouts")}</h3>
          <ul class="qd-run-list">
            <For
              each={layouts() ?? []}
              fallback={<li class="qd-hint">{t("quality:files.noLayouts")}</li>}
            >
              {(l) => (
                <li>
                  <span class="qd-mono">
                    {l.series}.{l.part}
                  </span>{" "}
                  <small class="qd-hint">
                    {t("quality:files.layoutOf", {
                      folder: l.folder,
                      pattern: l.pattern || "*",
                      n: l.columns.length,
                      count: l.columns.length,
                      by: l.saved_by_email ?? t("quality:files.unknownAccount"),
                    })}
                  </small>
                </li>
              )}
            </For>
          </ul>
        </Modal>
      );
    }}
  </Show>
);
