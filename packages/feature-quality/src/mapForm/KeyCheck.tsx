/**
 * How unique the chosen key is (decision 0111), shown beside the key while
 * it is chosen: asked a moment after the key last changed, counted by the
 * engine, a warning when keys repeat. Never blocks the save.
 */
import { createEffect, createSignal, on, onCleanup, Show, type Component } from "solid-js";
import { t } from "../i18n";
import type { KeyCheckAsked, KeyCheckOut } from "./api";
import { mapFormApi } from "./api";
import { followKeyCheck, keyVerdict } from "./keyCounts";
import { refusal } from "./refusal";

/** How long the key must stay unchanged before it is checked. */
const SETTLE_MS = 800;

type State =
  | { kind: "idle" }
  | { kind: "checking" }
  | { kind: "done"; out: KeyCheckOut }
  | { kind: "error"; text: string };

/** The counts' words, or a failure, as the form shows them. */
export const KeyCheckResult: Component<{ out: KeyCheckOut }> = (props) => {
  const verdict = () => (props.out.counts ? keyVerdict(props.out.counts) : undefined);
  return (
    <Show
      when={verdict()}
      fallback={<small class="qd-hint">{t("quality:mapForm.keyCheck.failed")}</small>}
    >
      {(v) => (
        <div class="qd-key-check" data-testid="key-check">
          <small class="qd-hint">
            {v().summary}
            <Show when={v().keyless}>{(k) => <> · {k()}</>}</Show>
          </small>
          <Show when={v().warning}>
            {(w) => (
              <p class="qd-warning" role="status">
                ⚠ {w()}
              </p>
            )}
          </Show>
        </div>
      )}
    </Show>
  );
};

/**
 * Checks `keyFields` with `ask` whenever it settles (empty: nothing);
 * an answer for a key changed since is dropped.
 */
export const KeyCheck: Component<{
  keyFields: string[];
  ask: (key: string[]) => Promise<KeyCheckAsked>;
}> = (props) => {
  const [state, setState] = createSignal<State>({ kind: "idle" });
  let round = 0;
  let settle: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => {
    round++;
    clearTimeout(settle);
  });
  const check = async (key: string[], mine: number) => {
    setState({ kind: "checking" });
    try {
      const out = await followKeyCheck(key, {
        ask: props.ask,
        read: mapFormApi.readKeyCheck,
        wait: (ms) => new Promise((r) => setTimeout(r, ms)),
        wanted: () => mine === round,
      });
      if (mine !== round) return;
      setState(out ? { kind: "done", out } : { kind: "idle" });
    } catch (err) {
      if (mine === round) setState({ kind: "error", text: refusal(err) });
    }
  };
  createEffect(
    on(
      () => props.keyFields.join("\u0000"),
      () => {
        const key = [...props.keyFields];
        const mine = ++round;
        clearTimeout(settle);
        if (key.length === 0) return setState({ kind: "idle" });
        settle = setTimeout(() => void check(key, mine), SETTLE_MS);
      },
    ),
  );
  return (
    <div class="qd-key-check-box" aria-live="polite">
      <Show when={state().kind === "checking"}>
        <small class="qd-hint">{t("quality:mapForm.keyCheck.checking")}</small>
      </Show>
      <Show when={state().kind === "done" && (state() as { out: KeyCheckOut }).out}>
        {(out) => <KeyCheckResult out={out()} />}
      </Show>
      <Show when={state().kind === "error" && (state() as { text: string }).text}>
        {(text) => <small class="qd-hint">{text()}</small>}
      </Show>
    </div>
  );
};
