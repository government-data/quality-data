import { createSignal, For, onCleanup, Show, type Component } from "solid-js";
import type { FormatOut } from "./api";
import { DiffModes, DiffView, diffMode } from "./DiffView";
import { t } from "./i18n";

/** How long «Copiado» shows after a copy. */
const COPIED_MS = 2000;

/** Puts `text` on the clipboard; `false` when the browser refuses. */
async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/** _Copy_: the text on the clipboard, «Copiado» for a moment. */
export const CopyButton: Component<{ text: string; title?: string }> = (props) => {
  const [copied, setCopied] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  return (
    <button
      type="button"
      class="fk-btn fk-btn--small"
      title={props.title ?? t("quality:code.copyTitle")}
      onClick={() => {
        void copyText(props.text).then((ok) => {
          if (!ok) return;
          setCopied(true);
          clearTimeout(timer);
          timer = setTimeout(() => setCopied(false), COPIED_MS);
        });
      }}
    >
      {copied() ? t("quality:code.copied") : t("quality:code.copy")}
    </button>
  );
};

/** One rule's code (decision 0117): read-only, monospace, with _Copy_. */
export const RuleCodeBlock: Component<{ id: string; code: string; onGo?: () => void }> = (
  props,
) => (
  <section class="qd-rule-code">
    <header class="qd-rule-code__head">
      <Show when={props.onGo} fallback={<span class="qd-mono">{props.id || "—"}</span>}>
        {(go) => (
          <button type="button" class="qd-link qd-mono" onClick={() => go()()}>
            {props.id || "—"}
          </button>
        )}
      </Show>
      <CopyButton text={props.code} title={t("quality:code.copyRule", { rule: props.id })} />
    </header>
    <pre class="qd-yaml qd-rule-code__text" aria-readonly="true">
      {props.code}
    </pre>
  </section>
);

/** A rule's code folded under «Ver código» (the map form, decision 0117). */
export const CodeDetails: Component<{ id: string; code: string }> = (props) => (
  <details class="qd-code-details">
    <summary>{t("quality:code.show")}</summary>
    <RuleCodeBlock id={props.id} code={props.code} />
  </details>
);

/**
 * _Code_ under the editor (decision 0117): what a save changes when it
 * formats the text (its diff), what is left as written, and each rule's
 * code as the file writes it.
 */
export const CodeTab: Component<{
  formatted?: FormatOut & { of: string };
  text: string;
  file: string;
  onGo: (line: number) => void;
}> = (props) => {
  const current = () => (props.formatted?.of === props.text ? props.formatted : undefined);
  return (
    <Show when={current()} fallback={<p class="qd-hint">{t("quality:editor.checking")}</p>}>
      {(f) => (
        <div class="qd-code-tab">
          <For each={f().left}>
            {(l) => (
              <p class="qd-warning" role="status">
                {t(`quality:code.left.${l.reason}`, { line: String(l.line ?? "") })}
              </p>
            )}
          </For>
          <Show
            when={f().changed}
            fallback={
              <Show when={f().left.length === 0}>
                <p class="qd-hint">{t("quality:code.saveSame")}</p>
              </Show>
            }
          >
            <details class="qd-code-tab__diff">
              <summary>{t("quality:code.saveChanges")}</summary>
              <DiffModes />
              <DiffView
                change={{ file: props.file, before: props.text, after: f().yaml }}
                mode={diffMode()}
              />
            </details>
          </Show>
          <Show
            when={f().rules.length > 0}
            fallback={<p class="qd-hint">{t("quality:code.none")}</p>}
          >
            <For each={f().rules}>
              {(r) => (
                <RuleCodeBlock
                  id={r.id}
                  code={r.code}
                  onGo={f().changed ? undefined : () => props.onGo(r.line)}
                />
              )}
            </For>
          </Show>
        </div>
      )}
    </Show>
  );
};
