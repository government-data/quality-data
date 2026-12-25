import { createEffect, type Component } from "solid-js";
import { useSearchParams } from "@solidjs/router";
import { Toaster } from "@knime-orchestador/feature-kit/ui";
import { MapFormHost } from "./mapForm/MapFormHost";
import { RunHost } from "./RunDialog";
import { openRun, runFromAddress } from "./runDialogState";

/**
 * A link to a dataset's runs (`?runs=<dataset>`, from a cut's notification
 * in the platform's bell): opens its runs dialog on its cuts, then leaves
 * the address as it was.
 */
const RunsFromAddress: Component = () => {
  const [search, setSearch] = useSearchParams<{ runs?: string }>();
  createEffect(() => {
    const dataset = runFromAddress(search.runs);
    if (search.runs === undefined) return;
    setSearch({ runs: undefined }, { replace: true });
    if (dataset) openRun(dataset, "cuts");
  });
  return null;
};

/**
 * What the app shows over every page: the toasts every action's outcome is
 * said in (Notify.tsx), the map form, opened from a toast or a table's
 * properties (decision 0111), and a dataset's runs, opened from its menu in
 * the tree, a toast or a link.
 */
export const Overlay: Component = () => (
  <>
    <Toaster />
    <MapFormHost />
    <RunHost />
    <RunsFromAddress />
  </>
);
