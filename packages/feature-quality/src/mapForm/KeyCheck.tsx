/**
 * How unique the chosen key is (decision 0111), shown beside the key while
 * it is chosen: asked a moment after the key last changed, counted by the
 * engine, a warning when keys repeat. It tells its parent where it stands
 * (`onPhase`): a new table's Publicar waits until it ended (the user's
 * ruling of 2026-12-28); a mapped dataset's save is not held by it.
 */
import { createEffect, createSignal, on, onCleanup, Show, type Component } from "solid-js";
import { t } from "../i18n";
import type { KeyCheckAsked, KeyCheckOut } from "./api";
import { mapFormApi } from "./api";
import { checkPhase, followKeyCheck, keyVerdict, type KeyCheckPhase } from "./keyCounts";
import { refusal } from "./refusal";

/** How long the key must stay unchanged before it is checked. */
const SETTLE_MS = 800;

type State =
  | { kind: "idle" }
  | { kind: "checking" }
  | { kind: "done"; out: KeyCheckOut }
  | { kind: "error"; text: string };

/** The counts' words, or a failure, as the form shows them (`files`: a files source's table). */
export const KeyCheckResult: Component<{ out: KeyCheckOut; files?: boolean }> = (props) => {
  const verdict = () =>
    props.out.counts ? keyVerdict(props.out.counts, props.files ?? false) : undefined;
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
  /** A files source's table: its warning speaks of the latest file winning. */
  files?: boolean;
  /** Where the check stands, each time it moves. */
  onPhase?: (phase: KeyCheckPhase) => void;
}> = (props) => {
  const [state, setState] = createSignal<State>({ kind: "idle" });
  // Between a key's change and its check's start the check is waited for too.
  const [settling, setSettling] = createSignal(false);
  let round = 0;
  let settle: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => {
    round++;
    clearTimeout(settle);
  });
  createEffect(() => props.onPhase?.(checkPhase(props.keyFields.length > 0, settling(), state())));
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
      setState(
        out
          ? { kind: "done", out }
          : { kind: "error", text: t("quality:mapForm.keyCheck.tookTooLong") },
      );
    } catch (err) {
      if (mine === round) setState({ kind: "error", text: refusal(err) });
    }
  };
  const start = (key: string[]) => {
    const mine = ++round;
    clearTimeout(settle);
    if (key.length === 0) {
      setSettling(false);
      return setState({ kind: "idle" });
    }
    setSettling(true);
    settle = setTimeout(() => {
      setSettling(false);
      void check(key, mine);
    }, SETTLE_MS);
  };
  createEffect(
    on(
      () => props.keyFields.join("\u0000"),
      () => start([...props.keyFields]),
    ),
  );
  return (
    <div class="qd-key-check-box" aria-live="polite">
      <Show when={settling() || state().kind === "checking"}>
        <small class="qd-hint">{t("quality:mapForm.keyCheck.checking")}</small>
      </Show>
      <Show when={!settling() && state().kind === "done" && (state() as { out: KeyCheckOut }).out}>
        {(out) => <KeyCheckResult out={out()} files={props.files} />}
      </Show>
      <Show when={!settling() && state().kind === "error" && (state() as { text: string }).text}>
        {(text) => (
          <small class="qd-hint">
            {text()}{" "}
            <button
              type="button"
              class="fk-btn fk-btn--sm"
              onClick={() => start([...props.keyFields])}
            >
              {t("quality:mapForm.keyCheck.again")}
            </button>
          </small>
        )}
      </Show>
    </div>
  );
};
