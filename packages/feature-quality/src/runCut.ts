/**
 * A cut extracted now (`POST /quality/datasets/{dataset}/cuts`): today's
 * cut, blocked or replaced as asked; what came of it said in a toast,
 * which opens the dataset's cuts or, when today's was kept, replaces it.
 * _Run now_ in the explorer and a test refused for want of a cut both ask
 * through it.
 */

import { cutsApi } from "./api";
import { t } from "./i18n";
import { notify, warn } from "./Notify";
import { openRun } from "./runDialogState";

export async function runCut(dataset: string, rerun: "block" | "replace"): Promise<void> {
  try {
    const out = await cutsApi.run(dataset, rerun);
    // Its progress is in the dataset's cuts: the toast opens them.
    notify(t(`quality:cuts.run.${out.outcome}`, { cut: out.cut }), false, {
      label: t("quality:cuts.run.view"),
      run: () => openRun(dataset, "cuts"),
    });
  } catch (err) {
    const body = (err as { body?: { outcome?: string; cut?: string; error?: string } }).body;
    if (body?.outcome === "blocked")
      warn(
        t("quality:cuts.run.blocked", { cut: body.cut ?? "" }),
        // Kept as asked: replacing it is one more step, the same call the
        // cuts dialog makes with "Replace it" (the API refuses one under way).
        rerun === "block"
          ? { label: t("quality:cuts.run.replace"), run: () => void runCut(dataset, "replace") }
          : undefined,
      );
    else if (body?.error === "no_source") warn(t("quality:cuts.run.noSource"));
    else notify(t("quality:common.saveError"), true);
  }
}
