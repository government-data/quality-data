import { Show, type Component } from "solid-js";
import { failureText, failureWords, splitReason } from "./cutFailure";
import { t } from "./i18n";
import { CopyButton } from "./RuleCode";

/** What a failed cut carries for its block. */
export interface FailedCut {
  failed_at?: string | null;
  error?: string | null;
  detail?: string | null;
  reference?: string | null;
}

/**
 * A failed cut's reason, laid out (2026-12-27): the step it failed at and
 * its class as a code tag on the head line, the cause as its own
 * paragraph, what to do on a line of its own, and the engine's words in a
 * wrapped, bordered box with _Copy_. The same block wherever a cut's
 * failure is shown (the runs dialog, a files source's page).
 */
export const CutFailure: Component<{ cut: FailedCut }> = (props) => {
  const words = () => failureWords(props.cut);
  const parts = () => splitReason(failureText(props.cut, words()));
  return (
    <Show when={props.cut.error}>
      {(error) => (
        <div class="qd-failure" role="group" aria-label={t("quality:cuts.failure")}>
          <div class="qd-failure__head">
            <Show when={props.cut.failed_at}>
              {(at) => (
                <span class="qd-failure__step">
                  {t(`quality:cuts.failedAt.${at()}`, { defaultValue: at() })}
                </span>
              )}
            </Show>
            <code class="qd-failure__class">{error()}</code>
          </div>
          <Show when={parts().cause}>
            <p class="qd-failure__cause">{parts().cause}</p>
          </Show>
          <Show when={parts().todo}>
            {(todo) => (
              <p class="qd-failure__todo">
                <strong>{t("quality:cuts.todo")}:</strong> {todo()}
              </p>
            )}
          </Show>
          <Show when={words().detail}>
            {(detail) => (
              <div class="qd-failure__engine">
                <div class="qd-failure__engine-head">
                  <span>{t("quality:cuts.engineTitle")}</span>
                  <CopyButton text={detail()} />
                </div>
                <pre>{detail()}</pre>
              </div>
            )}
          </Show>
        </div>
      )}
    </Show>
  );
};
