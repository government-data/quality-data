import { createResource, For, Show, type Component } from "solid-js";
import { formatNumber } from "@knime-orchestador/i18n";
import { filesApi } from "./filesApi";
import { changeOf } from "./filesFlow";
import { changeText } from "./FilesSetRow";
import { counted, t } from "./i18n";
import { MetadataAndChecks } from "./LayoutPreview";

/**
 * The files a files dataset's cut read (decision 0114): each with its
 * loaded and rejected rows, and its rejects by column and reason, what the
 * delivery must correct; those of the cut's newest run, a failed one's
 * too (a file it did not get to convert says so). Nothing for a dataset
 * read from a database. A file held out because its structure changed
 * says what changed (decision 0114, amendment of 2026-12-24). A
 * fixed-width file shows its header's data and its control totals; one that
 * disagrees is marked (its rows loaded all the same).
 */
export const CutFiles: Component<{ dataset: string; cut: string }> = (props) => {
  const [files] = createResource(
    () => [props.dataset, props.cut] as const,
    ([d, c]) => filesApi.cutFiles(d, c).catch(() => []),
  );
  return (
    <Show when={files()?.length}>
      <ul class="qd-cut-files">
        <For each={files()}>
          {(f) => (
            <li class="qd-cut-file">
              <div class="qd-cut-file__head">
                <span class="qd-mono qd-wrap">{f.name}</span>
                <Show
                  when={f.converted}
                  fallback={
                    <Show
                      when={changeOf({ change: f.held })}
                      fallback={<small class="qd-pill">{t("quality:files.notConverted")}</small>}
                    >
                      <small class="qd-pill qd-pill--error">{t("quality:flow.files.held")}</small>
                    </Show>
                  }
                >
                  <small class="qd-pill qd-pill--ok">{counted("rowsLoaded", f.loaded)}</small>
                  <Show when={f.rejected > 0}>
                    <small class="qd-pill qd-pill--warning">
                      {counted("rejected", f.rejected)}
                    </small>
                  </Show>
                </Show>
                <Show when={f.correction}>
                  <small class="qd-pill">{t("quality:files.correction")}</small>
                </Show>
              </div>
              <Show when={!f.converted && changeOf({ change: f.held })}>
                {(c) => <p class="qd-cut-file__note">{changeText(c())}</p>}
              </Show>
              <Show when={f.reasons.length}>
                <ul class="qd-cut-file__reasons">
                  <For each={f.reasons}>
                    {(r) => (
                      <li>
                        <span class="fk-num qd-cut-file__count">{formatNumber(r.rows)}</span>
                        <Show when={r.column} fallback={<span>{t("quality:files.wholeRow")}</span>}>
                          {(c) => <code>{c()}</code>}
                        </Show>
                        <span>
                          {t(`quality:files.rejects.${r.reason}`, { defaultValue: r.reason })}
                        </span>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
              <Show when={f.checks.some((c) => !c.ok)}>
                <div class="qd-cut-file__checks">
                  <small class="qd-pill qd-pill--warning">
                    {t("quality:files.layout.checksFailed", {
                      count: f.checks.filter((c) => !c.ok).length,
                    })}
                  </small>
                  <ul>
                    <For each={f.checks.filter((c) => !c.ok)}>
                      {(c) => (
                        <li>
                          <code>{c.name}</code>{" "}
                          {t("quality:files.layout.checkLine", {
                            expected: c.expected ?? "—",
                            found: c.found,
                          })}
                        </li>
                      )}
                    </For>
                  </ul>
                </div>
              </Show>
              <Show when={Object.keys(f.metadata).length > 0 || f.checks.length > 0}>
                <details class="qd-cut-file__more">
                  <summary>{t("quality:files.layout.metadata")}</summary>
                  <MetadataAndChecks metadata={f.metadata} checks={f.checks} masked={f.masked} />
                </details>
              </Show>
            </li>
          )}
        </For>
      </ul>
    </Show>
  );
};
