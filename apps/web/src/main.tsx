/* @refresh reload */
import "./i18n";
import { render } from "solid-js/web";
import { followStoredLang } from "@knime-orchestador/i18n";
import { App } from "./App";
import { watchTables } from "./shell/tableLabels";
import { initTheme } from "./shell/theme";
import "./shell/theme.css";
import "./shell/admin.css";

import { BASE } from "./shell/base";

// The module lives in the core's frame (/apps/quality/…), whose bar fills
// this one's top (the manifest's `frame.bar`): opened on its own, it goes
// there, at the same page.
if (window.top === window.self) {
  const { pathname, search, hash } = window.location;
  const rest = pathname.startsWith(BASE) ? pathname.slice(BASE.length) : pathname;
  window.location.replace(`/apps/quality${rest}${search}${hash}`);
}

const container = document.getElementById("root");
if (!container) {
  throw new Error("Root element #root not found");
}

// The remembered theme, before the app paints.
initTheme();
// The language the core's shell around the frame chose (the account menu's),
// followed while the page is open.
followStoredLang();
render(() => <App />, container);
// On a phone tables show as cards: each cell names its column.
watchTables();
