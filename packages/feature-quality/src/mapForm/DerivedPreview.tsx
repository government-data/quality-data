import { createSignal, For, Show, type Component } from "solid-js";
import { consoleApi, QualityError, type ConsoleOut } from "../api";
import { t } from "../i18n";
import { refusal } from "./refusal";

/**
 * The derived fields' preview (decision 0114, amendment of 2026-12-27,
 * ruling 7): the server's statement over the newest cut in silver, run by
 * the console as the person (`quality:QueryData`), masked as the console
 * masks, and its rows.
 */
/** How often a preview still running is asked after. */
const POLL_MS = 1000;

export type Preview =
  { phase: "running" } | { phase: "done"; out: ConsoleOut } | { phase: "refused"; why: string };

/** The preview's rows, or why there are none. */
export const PreviewRows: Component<{ preview: Preview }> = (props) => (
  <div class="qd-derived__preview" aria-live="polite">
    <Show when={props.preview.phase === "running"}>
      <p class="qd-hint">{t("quality:derived.previewRunning")}</p>
    </Show>
    <Show when={props.preview.phase === "refused" && props.preview}>
      {(p) => <p class="qd-error">{(p() as { why: string }).why}</p>}
    </Show>
    <Show when={props.preview.phase === "done" && (props.preview as { out: ConsoleOut }).out}>
      {(out) => {
        const failed = () => out().result?.error ?? (out().state === "failed" ? out().error : null);
        return (
          <Show
            when={!failed()}
            fallback={<p class="qd-error">{t("quality:derived.previewFailed")}</p>}
          >
            <p class="qd-hint">
              {t("quality:console.rows", { count: out().result?.rows.length ?? 0 })}
              <Show when={out().masked}> · {t("quality:console.masked")}</Show>
            </p>
            <div class="qd-console__rows qd-wide">
              <table class="table qd-table">
                <thead>
                  <tr>
                    <For each={out().result?.columns ?? []}>
                      {(c) => <th class="qd-mono">{c}</th>}
                    </For>
                  </tr>
                </thead>
                <tbody>
                  <For each={out().result?.rows ?? []}>
                    {(r) => (
                      <tr>
                        <For each={r}>
                          {(v) => (
                            <td class="qd-mono">
                              {v === null ? (
                                <span class="qd-muted">{t("quality:console.null")}</span>
                              ) : (
                                String(v)
                              )}
                            </td>
                          )}
                        </For>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </div>
          </Show>
        );
      }}
    </Show>
  </div>
);

/** The preview of the checked fields, run through the console as the person. */
export function usePreview() {
  const [preview, setPreview] = createSignal<Preview>();
  const follow = async (job: string) => {
    try {
      const out = await consoleApi.read(job);
      if (out.state === "done" || out.state === "failed") return setPreview({ phase: "done", out });
    } catch (err) {
      return setPreview({ phase: "refused", why: refusal(err) });
    }
    setTimeout(() => void follow(job), POLL_MS);
  };
  const run = async (statement: string) => {
    setPreview({ phase: "running" });
    try {
      const { job } = await consoleApi.run(statement);
      setTimeout(() => void follow(job), POLL_MS);
    } catch (err) {
      const why =
        err instanceof QualityError && err.status === 403
          ? t("quality:derived.previewForbidden")
          : refusal(err);
      setPreview({ phase: "refused", why });
    }
  };
  return { preview, run, clear: () => setPreview(undefined) };
}
