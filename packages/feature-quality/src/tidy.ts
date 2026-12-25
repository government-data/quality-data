import { createEffect, createSignal, on } from "solid-js";
import { rulesApi, type CheckOut, type FormatOut } from "./api";
import { tidies } from "./editor";

/**
 * _Format_ (decision 0117, after 0041's _Tidy_): the text as a save writes
 * it, shown as one edit, undone like any other.
 */
export function createTidy(
  text: () => string | undefined,
  show: (yaml: string) => void,
  check: () => CheckOut | undefined,
  formatted?: () => (FormatOut & { of: string }) | undefined,
) {
  // Whether the last _Format_ found nothing it could do (a file that does
  // not read); cleared by the next check.
  const [stuck, setStuck] = createSignal(false);
  createEffect(on(check, () => setStuck(false), { defer: true }));
  const known = () => {
    const f = formatted?.();
    return f && f.of === text() ? f : undefined;
  };
  return {
    can: () => {
      const f = known();
      if (f) return f.changed || f.left.some((l) => l.reason === "unreadable");
      return (check()?.findings ?? []).some((f) => tidies(f.code) || f.code === "QR001");
    },
    stuck,
    run: () => {
      const yaml = text();
      if (yaml === undefined) return;
      void rulesApi.format(yaml).then((out) => {
        if (out.yaml !== yaml) show(out.yaml);
        else setStuck(true);
      });
    },
  };
}
