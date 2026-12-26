import { formatNumber, lang, registerLocales, t as text } from "@knime-orchestador/i18n";
import { createSignal } from "solid-js";
import en from "./locales/en.json";
import es from "./locales/es.json";

/** The quality texts (sources, schedules and cuts, drafts), under `quality:`. */
registerLocales("quality", { es, en });

/** The six words an entity names its owners by (decision 0112). */
export interface Words {
  owner?: string | null;
  owners?: string | null;
  group?: string | null;
  groups?: string | null;
  record?: string | null;
  records?: string | null;
}

/** The words in each language. */
export interface OwnerLabels {
  es: Words;
  en: Words;
}

/** The defaults, until the installation's arrive (decision 0112, ruling 6). */
export const DEFAULT_LABELS: OwnerLabels = {
  es: {
    owner: "responsable",
    owners: "responsables",
    group: "grupo",
    groups: "grupos",
    record: "registro",
    records: "registros",
  },
  en: {
    owner: "owner",
    owners: "owners",
    group: "group",
    groups: "groups",
    record: "record",
    records: "records",
  },
};

const [labels, setLabels] = createSignal<OwnerLabels>(DEFAULT_LABELS);

/** The installation's words, as `GET /quality/owners` gives them. */
export function setOwnerLabels(next: OwnerLabels): void {
  setLabels(next);
}

const capital = (w: string) => w.charAt(0).toLocaleUpperCase() + w.slice(1);

/**
 * The words as the texts' values: `{{owner}}`, `{{owners}}`, `{{group}}`…
 * and capitalised `{{Owner}}`, `{{Owners}}`… in the active language, each
 * a default where the installation gives none.
 */
export function ownerWords(): Record<string, string> {
  const l = lang();
  const mine = labels()[l] ?? {};
  const fallback = DEFAULT_LABELS[l];
  const out: Record<string, string> = {};
  for (const k of ["owner", "owners", "group", "groups", "record", "records"] as const) {
    const w = (mine[k] ?? "").trim() || (fallback[k] as string);
    out[k] = w;
    out[capital(k)] = capital(w);
  }
  return out;
}

/** A quality text, the entity's words for owners filled in (decision 0112). */
export function t(key: string, values?: Record<string, unknown>): string {
  return text(key, { ...ownerWords(), ...(values ?? {}) });
}

/**
 * A count and its noun, singular or plural as the count asks
 * (`quality:counted.<noun>_one|_other`): "1 archivo", "3 archivos". The
 * number is written in the active language; `extra` fills other values of
 * the fragment (`{{total}}`, or `{{n}}` when the number said is not the one counted).
 */
export function counted(noun: string, count: number, extra?: Record<string, unknown>): string {
  return t(`quality:counted.${noun}`, { count, n: formatNumber(count), ...extra });
}
