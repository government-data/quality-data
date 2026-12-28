import { describe, expect, it } from "vitest";
import en from "./locales/en.json";
import es from "./locales/es.json";

type Tree = { [k: string]: string | Tree };

declare global {
  interface ImportMeta {
    /** Vite's glob import (the package's tsconfig has no Vite types). */
    glob: (
      patterns: string[],
      options: { query: string; import: string; eager: true },
    ) => Record<string, unknown>;
  }
}

function keys(tree: Tree, at = ""): Set<string> {
  const out = new Set<string>();
  for (const [k, v] of Object.entries(tree)) {
    const path = at ? `${at}.${k}` : k;
    if (typeof v === "string") out.add(path);
    else for (const p of keys(v, path)) out.add(p);
  }
  return out;
}

/** The package's sources, as text (Vite's glob), its tests left out. */
const files = import.meta.glob(["./**/*.ts", "./**/*.tsx", "!./**/*.test.*"], {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;

describe("the quality texts", () => {
  const langs = { es: keys(es as Tree), en: keys(en as Tree) };
  const has = (all: Set<string>, k: string) =>
    all.has(k) || all.has(`${k}_one`) || all.has(`${k}_other`);

  it("say the same keys in Spanish and English", () => {
    expect([...langs.es].filter((k) => !langs.en.has(k))).toEqual([]);
    expect([...langs.en].filter((k) => !langs.es.has(k))).toEqual([]);
  });

  it("have every key the code names literally, in both languages", () => {
    expect(Object.keys(files).length).toBeGreaterThan(50);
    const missing: string[] = [];
    for (const [file, text] of Object.entries(files)) {
      for (const m of text.matchAll(/t\(\s*["']quality:([\w.]+)["']/g)) {
        for (const [lang, all] of Object.entries(langs))
          if (!has(all, m[1])) missing.push(`${lang} ${m[1]} (${file})`);
      }
    }
    expect(missing).toEqual([]);
  });

  it("name every verdict and every reason of a zero load, which the loads' page builds", () => {
    const built = [
      ...["off", "learning", "normal", "empty", "anomaly", "level_shift"].map(
        (v) => `loads.verdict.${v}`,
      ),
      ...["yes", "no", "table", "source", "newFiles", "rows"].map((w) => `loads.zero.${w}`),
    ];
    for (const [lang, all] of Object.entries(langs))
      expect(built.filter((k) => !all.has(k)).map((k) => `${lang} ${k}`)).toEqual([]);
  });
});
