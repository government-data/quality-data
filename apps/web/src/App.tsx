import { Route, Router } from "@solidjs/router";
import { For, type Component, type ParentProps } from "solid-js";
import { lang } from "@knime-orchestador/i18n";
import { sessionExpired } from "@knime-orchestador/feature-kit";
import { AppQueryProvider } from "@knime-orchestador/query/provider";
import { AdminLayout } from "./shell/AdminLayout";
import { FeatureRoutes } from "./shell/routes";
import { RequireSession } from "./auth/session";
import { BASE } from "./shell/base";

/**
 * Every page needs the core's session; the module's chrome wraps whatever
 * feature route matched.
 */
const Shell: Component<ParentProps> = (props) => (
  <RequireSession>
    <AdminLayout>{props.children}</AdminLayout>
  </RequireSession>
);

/**
 * The quality module's web (core decision 0107), opened in the core's
 * frame. It provides the shared TanStack Query client: an answer of 401
 * forgets what the features kept and goes to sign in at the core, coming
 * back here afterwards.
 */
export const App: Component = () => {
  return (
    <AppQueryProvider onUnauthorized={sessionExpired}>
      {/* In another language the app is built again (no page reload): what
          a screen worked out once from the texts follows too. The cached
          data stays. */}
      <For each={[lang()]}>
        {() => (
          <Router base={BASE}>
            <Route path="/" component={Shell}>
              {FeatureRoutes()}
            </Route>
          </Router>
        )}
      </For>
    </AppQueryProvider>
  );
};
