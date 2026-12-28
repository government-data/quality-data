import { createResource, createRoot, lazy, type Component, type Resource } from "solid-js";
import { defineFeature, onSignOut } from "@knime-orchestador/feature-kit";
import { may, me, type Me } from "./api";
import { t } from "./i18n";
import { loadOwnerLabels } from "./ownerLabels";
import { forgetAll } from "./reveal";

// A view's reasons kept in the tab end with the session (decision 0069, point 5).
onSignOut(forgetAll);

const view = <M,>(load: () => Promise<M>, pick: (m: M) => Component) =>
  lazy(() => load().then((m) => ({ default: pick(m) })));

// What the person may do, read the first time the sidebar asks (not on the
// sign-in page) and owned by a root of its own; the API checks again.
let actions: Resource<Me> | undefined;
const who = () =>
  (actions ??= createRoot(() => {
    // The entity's words for owners, with what the person may do.
    void loadOwnerLabels();
    return createResource(me)[0];
  }))();

/** A page for whoever holds one of `need`; the others see a refusal (the API refuses them too). */
const only = <M,>(need: string[], load: () => Promise<M>, pick: (m: M) => Component) =>
  lazy(() =>
    Promise.all([import("./Guarded"), load()]).then(([g, m]) => ({
      default: g.guarded(() => {
        const w = who();
        return w && need.some((action) => may(w, action));
      }, pick(m)),
    })),
  );
const SOURCES = ["quality:ViewSources"];
const RULES = ["quality:ViewRules"];

/**
 * Quality: the sources (0036), the cuts and schedules (0035), the rules
 * (0019) and the drafts (0021, 0038), reached from the explorer, its panel
 * in the sidebar (0043), with no entries of its own. Each page shows only to
 * whoever holds its action (an owner, decision 0098, none of them), and
 * the API checks again.
 */
export const qualityFeature = defineFeature({
  id: "quality",
  // The toasts every action's outcome is said in (Notify.tsx): without them
  // mounted, _Run now_ and every save said nothing at all; and the map form
  // (decision 0111). Loaded as the pages are (the kit's UI is JSX, which
  // this module's own tests leave out).
  overlay: view(
    () => import("./Overlay"),
    (m) => m.Overlay,
  ),
  get title() {
    return t("quality:nav.sources");
  },
  panel: {
    get label() {
      return t("quality:explorer.title");
    },
    component: view(
      () => import("./Explorer"),
      (m) => m.Explorer,
    ),
    visible: () => may(who(), "quality:ViewRules") || may(who(), "quality:ViewSources"),
  },
  routes: [
    {
      path: "/quality",
      component: view(
        () => import("./Start"),
        (m) => m.Start,
      ),
    },
    {
      path: "/quality/sources",
      component: only(
        SOURCES,
        () => import("./SourcesPage"),
        (m) => m.SourcesPage,
      ),
    },
    {
      path: "/quality/sources/:source/files",
      component: only(
        SOURCES,
        () => import("./SourceFilesPage"),
        (m) => m.SourceFilesPage,
      ),
    },
    {
      path: "/quality/sources/:source/monitoring",
      component: only(
        SOURCES,
        () => import("./SourceLoadsPage"),
        (m) => m.SourceLoadsPage,
      ),
    },
    {
      path: "/quality/rules",
      component: only(
        RULES,
        () => import("./RulesPage"),
        (m) => m.RulesPage,
      ),
    },
    {
      path: "/quality/rules/:dataset/:file",
      component: only(
        RULES,
        () => import("./RuleEditorPage"),
        (m) => m.RuleEditorPage,
      ),
    },
    {
      path: "/quality/table",
      component: only(
        [...SOURCES, ...RULES],
        () => import("./TablePage"),
        (m) => m.TablePage,
      ),
    },
    {
      path: "/quality/records",
      component: only(
        SOURCES,
        () => import("./RecordsPage"),
        (m) => m.RecordsPage,
      ),
    },
  ],
});

export default qualityFeature;
