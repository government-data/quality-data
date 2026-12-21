/**
 * `useDraft`: a Solid form's unsaved values kept by the core while the person
 * types (see `drafts.ts`), and offered back when the form opens again —
 * never restored silently. Show the offer with `DraftOffer` (`./ui`).
 *
 * Mirrored in the quality module's feature-kit (same file): keep both alike.
 */

import { createEffect, createMemo, createSignal, on, onCleanup, type Accessor } from "solid-js";
import {
  coreDraftTransport,
  DraftKeeper,
  type DraftTransport,
  type KeptDraft,
} from "./draftKeeper";
import { excludedNames } from "./drafts";

/** What `useDraft` is told besides the key and the values. */
export interface DraftOptions<T> {
  /** Field names never kept (secrets, personal data), besides the secret-looking ones. */
  exclude?: readonly string[];
  /** Whether the form shows its loaded values (edits count from then). Default: at once. */
  ready?: Accessor<boolean>;
  /** Put recovered values back into the form. */
  restore: (values: Partial<T>) => void;
  /** Another way to the core (tests). */
  transport?: DraftTransport;
}

/** What a form gets back. */
export interface DraftHandle {
  /** The draft found when the form opened, until recovered or discarded. */
  offered: Accessor<KeptDraft | undefined>;
  /** Put the offered draft back into the form. */
  recover: () => void;
  /** Throw the offered draft away. */
  discard: () => void;
  /** The form was saved or cancelled: forget its draft. */
  done: () => Promise<void>;
  /** The form's element: its password and marked fields are never kept. */
  attach: (el: HTMLElement) => void;
}

/**
 * Keep `values()` as the draft of `key()` while the form is dirty: saved
 * about two seconds after the last change, forgotten when the form is back
 * as loaded, saved or cancelled (`done`). A save the core refuses with 401
 * is dropped: the session guard takes the page to sign in.
 */
export function useDraft<T extends object>(
  key: Accessor<string> | string,
  values: Accessor<T>,
  options: DraftOptions<T>,
): DraftHandle {
  // Memos: the key and readiness count only when their value changes (a
  // `ready` reading the form's values must not start the form again).
  const keyOf = createMemo(typeof key === "string" ? () => key : key);
  let root: HTMLElement | undefined;
  const fixed = options.exclude ?? [];
  const keeper = new DraftKeeper(keyOf(), {
    transport: options.transport ?? coreDraftTransport(),
    current: () => values() as Record<string, unknown>,
    exclude: () => [...fixed, ...excludedNames(root)],
  });
  const [offered, setOffered] = createSignal<KeptDraft>();
  const ready = createMemo(options.ready ?? (() => true));

  // The form loaded (or moved to another entity): start there, then look
  // for a draft to offer.
  createEffect(
    on([keyOf, ready], ([k, isReady]) => {
      setOffered(undefined);
      if (!isReady) return;
      keeper.start(k);
      void keeper.find().then((found) => {
        if (found && keyOf() === k) setOffered(found);
      });
    }),
  );

  // Every change of the values while the form is started: a debounced save.
  createEffect(
    on(
      () => JSON.stringify(values()),
      () => {
        if (keeper.started && !offered()) keeper.touch();
      },
      { defer: true },
    ),
  );

  // Leaving the page with a save waiting: send it now (keepalive).
  const leaving = () => {
    if (keeper.waiting) {
      keeper.stop();
      void keeper.flush();
    }
  };
  window.addEventListener("pagehide", leaving);
  onCleanup(() => {
    window.removeEventListener("pagehide", leaving);
    leaving();
  });

  return {
    offered,
    recover() {
      const draft = offered();
      if (!draft) return;
      setOffered(undefined);
      options.restore(draft.values as Partial<T>);
      keeper.recovered(draft.values);
    },
    discard() {
      setOffered(undefined);
      void keeper.forget();
    },
    async done() {
      setOffered(undefined);
      await keeper.forget();
    },
    attach(el) {
      root = el;
    },
  };
}
