import { createResource, For, Show, type Component } from "solid-js";
import { formatNumber } from "@knime-orchestador/i18n";
import { filesApi } from "./filesApi";
import { changeOf } from "./filesFlow";
import { changeText } from "./FilesSetRow";
import { counted, t } from "./i18n";

/**
 * The files a files dataset's cut read (decision 0114): each with its
 * loaded and rejected rows, and its rejects by column and reason, what the
 * delivery must correct; those of the cut's newest run, a failed one's
 * too (a file it did not get to convert says so). Nothing for a dataset
 * read from a database. A file held out because its structure changed
 * says what changed (decision 0114, amendment of 2026-12-24).
 */
export const CutFiles: Component<{ dataset: string; cut: string }> = (props) => {
  const [files] = createResource(
    () => [props.dataset, props.cut] as const,
    ([d, c]) => filesApi.cutFiles(d, c).catch(() => []),
  );
  return (
    <Show when={files()?.length}>
      <ul class="qd-hint qd-run-detail">
        <For each={files()}>
          {(f) => (
            <li>
              <Show
                when={f.converted}
                fallback={
                  <Show
                    when={changeOf({ change: f.held })}
                    fallback={t("quality:files.cutFileNotConverted", { name: f.name })}
                  >
                    {(c) => (
                      <>
                        <small class="qd-pill qd-pill--error">{t("quality:flow.files.held")}</small>{" "}
                        {f.name}: {changeText(c())}
                      </>
                    )}
                  </Show>
                }
              >
                {t("quality:files.cutFile", {
                  name: f.name,
                  loaded: counted("rowsLoaded", f.loaded),
                  rejected: counted("rejected", f.rejected),
                })}
              </Show>
              <Show when={f.correction}>
                {" "}
                <small class="qd-pill">{t("quality:files.correction")}</small>
              </Show>
              <Show when={f.reasons.length}>
                <ul>
                  <For each={f.reasons}>
                    {(r) => (
                      <li>
                        {formatNumber(r.rows)} · {r.column ?? t("quality:files.wholeRow")}:{" "}
                        {t(`quality:files.rejects.${r.reason}`, { defaultValue: r.reason })}
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
            </li>
          )}
        </For>
      </ul>
    </Show>
  );
};
