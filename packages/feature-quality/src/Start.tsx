import { Navigate, useLocation } from "@solidjs/router";
import { Show, createResource, type Component } from "solid-js";
import { may, me } from "./api";

/**
 * Where the module starts (`/quality/`, its menu entry): the rules for
 * whoever may read them, else the sources; the pages refuse whoever may
 * read neither. The address's query goes along (a notification's link
 * `/apps/quality?runs=<dataset>` opens that dataset's runs on either page).
 */
export const Start: Component = () => {
  const [who] = createResource(() => me().catch(() => undefined));
  const location = useLocation();
  return (
    <Show when={!who.loading}>
      <Navigate
        href={`${may(who(), "quality:ViewRules") ? "/quality/rules" : "/quality/sources"}${location.search}`}
      />
    </Show>
  );
};
