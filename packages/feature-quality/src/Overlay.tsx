import type { Component } from "solid-js";
import { Toaster } from "@knime-orchestador/feature-kit/ui";
import { MapFormHost } from "./mapForm/MapFormHost";

/**
 * What the app shows over every page: the toasts every action's outcome is
 * said in (Notify.tsx) and the map form, opened from a toast or a table's
 * properties (decision 0111).
 */
export const Overlay: Component = () => (
  <>
    <Toaster />
    <MapFormHost />
  </>
);
