import { createSignal } from "solid-js";

/**
 * The theme: light, dark, or the system's (`auto`). Kept where the
 * documentation keeps it (Starlight's `starlight-theme`: empty, the system's),
 * so the app and the docs share it; applied as `data-theme` on <html>, which
 * theme.css honours over the system's preference.
 */
export type Theme = "light" | "dark" | "auto";

export const THEMES: Theme[] = ["light", "dark", "auto"];

const STORAGE_KEY = "starlight-theme";

/** The theme a stored value names: empty or anything else, the system's. */
export function themeOf(value: string | null): Theme {
  return value === "light" || value === "dark" ? value : "auto";
}

function stored(): Theme {
  try {
    return themeOf(localStorage.getItem(STORAGE_KEY));
  } catch {
    return "auto";
  }
}

const [current, setCurrent] = createSignal<Theme>(stored());

/** The theme chosen. */
export const theme = current;

function apply(t: Theme) {
  if (t === "auto") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = t;
}

/** Choose the theme: applied at once and remembered in this browser. */
export function setTheme(t: Theme): void {
  try {
    localStorage.setItem(STORAGE_KEY, t === "auto" ? "" : t);
  } catch {
    // Without storage, it lasts until a reload.
  }
  apply(t);
  setCurrent(t);
}

/**
 * Whether a `storage` event changed the theme: its key, or every key at
 * once (`clear()`, a null key).
 */
export function touchesTheme(key: string | null): boolean {
  return key === null || key === STORAGE_KEY;
}

/**
 * Apply the remembered theme, before the app paints, and follow it when it
 * is chosen in another document of this origin: the core's shell around a
 * module's frame, or another tab. The browser tells every other document of
 * the origin (`storage` event), not the one that wrote it.
 */
export function initTheme(): void {
  apply(current());
  window.addEventListener("storage", (e) => {
    if (e.storageArea !== localStorage || !touchesTheme(e.key)) return;
    const t = stored();
    apply(t);
    setCurrent(t);
  });
}
