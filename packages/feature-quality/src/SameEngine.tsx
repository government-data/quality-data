import { For, Show, type Component } from "solid-js";
import { t } from "./i18n";
import { sameEngineText, type EngineView } from "./sources";

/**
 * A source that reaches the same engine as other sources through another
 * address or port: a warning, never a refusal (the list names only the
 * sources the person may see). With `onOpen`, a button per other source
 * opens it.
 */
export const SameEngineNote: Component<{
  source: EngineView;
  onOpen?: (name: string) => void;
}> = (props) => (
  <Show when={sameEngineText(props.source)}>
    {(text) => (
      <div class="qd-files-warning qd-same-engine" role="status">
        <p>{text()}</p>
        <Show when={props.onOpen}>
          {(open) => (
            <p>
              <For each={props.source.same_engine_as}>
                {(name) => (
                  <button type="button" class="fk-btn fk-btn--sm" onClick={() => open()(name)}>
                    {t("quality:sources.openTaken", { source: name })}
                  </button>
                )}
              </For>
            </p>
          )}
        </Show>
      </div>
    )}
  </Show>
);

/**
 * The warning's short form, beside a source's name, its whole text on
 * hover; `compact` (the explorer's narrow tree): a sign only.
 */
export const SameEngineMark: Component<{ source: EngineView; compact?: boolean }> = (props) => (
  <Show when={sameEngineText(props.source, true)}>
    {(short) => (
      <span
        class="qd-pill qd-pill--warning qd-same-engine-mark"
        title={sameEngineText(props.source)}
        aria-label={short()}
      >
        {props.compact ? "!" : short()}
      </span>
    )}
  </Show>
);
