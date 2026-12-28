import { createResource, Show, type Component } from "solid-js";
import { A } from "@solidjs/router";
import { rulesApi } from "./api";
import { propertiesPath } from "./explorer";
import { t } from "./i18n";

/** Lucide's `info`, as the tree's properties icon. */
const InfoIcon: Component = () => (
  <svg
    width="14"
    height="14"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="2"
    stroke-linecap="round"
    aria-hidden="true"
  >
    <circle cx="12" cy="12" r="10" />
    <path d="M12 16v-5M12 8h.01" />
  </svg>
);

/**
 * «Propiedades» in the rules editor's head: the properties of the table
 * the dataset reads (origin, ETL, lake; decision 0108), a button as its
 * neighbours (_Historial_); nothing for a dataset read from no table.
 */
export const PropertiesButton: Component<{ dataset: string }> = (props) => {
  const [datasets] = createResource(() => rulesApi.datasets().catch(() => []));
  const from = () => datasets()?.find((d) => d.name === props.dataset)?.from ?? undefined;
  return (
    <Show when={from()}>
      {(f) => (
        <A
          class="fk-btn qd-props-button"
          title={t("quality:explorer.props.openOf", { table: f().table })}
          aria-label={t("quality:explorer.props.openOf", { table: f().table })}
          href={propertiesPath({
            source: f().source,
            database: f().database ?? undefined,
            schema: f().schema ?? "",
            table: f().table,
          })}
        >
          <InfoIcon />
          <span>{t("quality:explorer.props.open")}</span>
        </A>
      )}
    </Show>
  );
};
