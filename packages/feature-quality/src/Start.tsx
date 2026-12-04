import { Navigate } from "@solidjs/router";
import { Show, createResource, type Component } from "solid-js";
import { may, me } from "./api";

/**
 * Where the module starts (`/quality/`, its menu entry): the rules for
 * whoever may read them, else the sources; the pages refuse whoever may
 * read neither.
 */
export const Start: Component = () => {
  const [who] = createResource(() => me().catch(() => undefined));
  return (
    <Show when={!who.loading}>
      <Navigate
        href={may(who(), "quality:ViewRules") ? "/quality/rules" : "/quality/sources"}
      />
    </Show>
  );
};
