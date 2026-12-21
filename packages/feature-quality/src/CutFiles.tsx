import { createResource, For, Show, type Component } from "solid-js";
import { formatNumber } from "@knime-orchestador/i18n";
import { filesApi } from "./filesApi";
import { t } from "./i18n";

/**
 * The files a files dataset's cut read (decision 0114): each with its
 * loaded and rejected rows, and its rejects by column and reason, what the
 * delivery must correct. Nothing for a dataset read from a database.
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
              {t("quality:files.cutFile", {
                name: f.name,
                loaded: formatNumber(f.loaded),
                rejected: formatNumber(f.rejected),
              })}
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
