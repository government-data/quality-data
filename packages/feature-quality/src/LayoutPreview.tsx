import { createSignal, For, Show, type Component } from "solid-js";
import { filesApi, type Layout, type Preview } from "./filesApi";
import { t } from "./i18n";
import { metadataLabel } from "./layoutModel";
import { refusedWith } from "./reason";

/** A reject's reason in words (its code when the dialog has no text for it). */
function rejectText(reason: string): string {
  const key = `quality:files.rejects.${reason}`;
  const s = t(key);
  return s === key ? reason : s;
}

/** The header's metadata and the control totals, as a cut would keep them. */
export const MetadataAndChecks: Component<{
  metadata: Record<string, string>;
  checks: Preview["controls"];
  /** The values masked: no quality:ViewPersonalData on the data they belong to. */
  masked?: boolean;
}> = (props) => (
  <>
    <Show when={Object.keys(props.metadata).length > 0}>
      <h4>{t("quality:files.layout.metadata")}</h4>
      <Show when={props.masked}>
        <p class="qd-hint">{t("quality:files.layout.metadataMasked")}</p>
      </Show>
      <dl class="qd-facts">
        <For each={Object.entries(props.metadata)}>
          {([k, v]) => (
            <>
              <dt class="qd-mono">{metadataLabel(k)}</dt>
              <dd>{v}</dd>
            </>
          )}
        </For>
      </dl>
    </Show>
    <Show when={props.checks.length > 0}>
      <h4>{t("quality:files.layout.controls")}</h4>
      <ul class="qd-list">
        <For each={props.checks}>
          {(c) => (
            <li classList={{ "qd-error": !c.ok }}>
              {c.ok ? "✓" : "✗"} {c.name}:{" "}
              {t("quality:files.layout.checkLine", {
                expected: c.expected ?? "—",
                found: c.found,
              })}
            </li>
          )}
        </For>
      </ul>
    </Show>
  </>
);

/**
 * The layout tried on the file it is made from: its first rows, its
 * rejects with their reasons, the header's metadata and the control
 * totals over what was read (the cut checks the whole file).
 */
export const LayoutPreview: Component<{
  source: string;
  folder: string;
  file: string;
  layout: Layout;
}> = (props) => {
  const [preview, setPreview] = createSignal<Preview>();
  const [error, setError] = createSignal<{ e: unknown }>();
  const [busy, setBusy] = createSignal(false);
  const run = async () => {
    setError(undefined);
    setBusy(true);
    try {
      setPreview(await filesApi.preview(props.source, props.folder, props.file, props.layout));
    } catch (e) {
      setPreview(undefined);
      setError({ e });
    } finally {
      setBusy(false);
    }
  };
  return (
    <section class="qd-files-preview" aria-label={t("quality:files.layout.preview")}>
      <button type="button" class="fk-btn" disabled={busy()} onClick={() => void run()}>
        {t("quality:files.layout.preview")}
      </button>
      <Show when={error()}>
        {(err) => <p class="qd-error">{refusedWith("quality:files.refused", err().e)}</p>}
      </Show>
      <Show when={preview()}>
        {(p) => (
          <>
            <p class="qd-hint">
              {t("quality:files.layout.previewCounts", {
                loaded: p().loaded,
                rejected: p().rejected,
              })}
              <Show when={p().partial}> {t("quality:files.layout.previewPartial")}</Show>
              <Show when={p().masked}> {t("quality:files.layout.previewMasked")}</Show>
            </p>
            <div class="qd-scroll">
              <table class="qd-table">
                <thead>
                  <tr>
                    <For each={p().columns}>{(c) => <th class="qd-mono">{c}</th>}</For>
                  </tr>
                </thead>
                <tbody>
                  <For each={p().rows}>
                    {(r) => (
                      <tr>
                        <For each={r}>{(v) => <td>{v}</td>}</For>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </div>
            <Show when={p().rejects.length > 0}>
              <h4>{t("quality:files.layout.rejects")}</h4>
              <ul class="qd-list">
                <For each={p().rejects}>
                  {(r) => (
                    <li>
                      {t("quality:files.layout.rejectLine", {
                        line: r.line,
                        column: r.column ?? t("quality:files.wholeRow"),
                        reason: rejectText(r.reason),
                      })}{" "}
                      <code>{r.text}</code>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
            <MetadataAndChecks metadata={p().metadata} checks={p().controls} />
          </>
        )}
      </Show>
    </section>
  );
};
