import type { FindingOut, RuleView } from "./api";
import { ruleLine } from "./editor";

/** A rules file with a rule added for a field, and the line it starts on (1-based). */
export interface WithNewRule {
  yaml: string;
  id: string;
  line: number;
}

const indent = (line: string) => line.length - line.trimStart().length;
const blank = (line: string) => !line.trim() || line.trimStart().startsWith("#");

/** An id no rule of the file has yet: `<field>-01`, `<field>-02`… */
export function freeId(yaml: string, field: string): string {
  const taken = new Set([...yaml.matchAll(/^\s*-?\s*id:\s*["']?([^"'\s#]+)/gm)].map((m) => m[1]));
  for (let n = 1; ; n++) {
    const id = `${field}-${String(n).padStart(2, "0")}`;
    if (!taken.has(id)) return id;
  }
}

/** Words YAML would read as something else than text. */
const SPECIAL = /^(true|false|yes|no|on|off|y|n|null|~)$/i;

/**
 * A text as a YAML value: plain when it reads back the same (lint `QR203`
 * would take its quotes away), else double-quoted.
 */
export function yamlText(text: string): string {
  const plain = /^\p{L}[^:#"'\n]*$/u.test(text) && !text.endsWith(" ") && !SPECIAL.test(text);
  return plain ? text : JSON.stringify(text);
}

/**
 * The file with `alert` on the rule `rule` (lint `QR021`'s quick fix):
 * its empty `alert:` filled, or the line added at the end of the rule;
 * `undefined` when the file has no such rule.
 */
export function withAlert(yaml: string, rule: string, alert: string): string | undefined {
  const at = ruleLine(yaml, rule);
  if (!at) return undefined;
  const lines = yaml.split("\n");
  const col = lines[at - 1].indexOf("id:");
  const line = `${" ".repeat(col)}alert: ${yamlText(alert)}`;
  let last = at - 1;
  for (let i = at; i < lines.length; i++) {
    const l = lines[i];
    if (blank(l)) continue;
    if (indent(l) < col || (indent(l) === col && l.trimStart().startsWith("-"))) break;
    if (indent(l) === col && /^alert\s*:/.test(l.trimStart())) {
      lines[i] = line;
      return lines.join("\n");
    }
    last = i;
  }
  lines.splice(last + 1, 0, line);
  return lines.join("\n");
}

/** The rule lint says has no alert (`QR021`) and the one its check proposes. */
export function proposedAlert(
  f: FindingOut,
  rules: RuleView[],
  alerts: Record<string, string> | undefined,
): { rule: string; alert: string } | undefined {
  if (f.code !== "QR021" || !f.rule || !alerts) return undefined;
  const id = f.rule;
  const read = rules.find((r) => r.id === id || r.id.startsWith(`${id}.`));
  const alert = read && alerts[read.pattern];
  return alert ? { rule: id.split(".")[0], alert } : undefined;
}

/**
 * The file with a rule for `field` at the end of its `rules:` list, its
 * pattern `required` for the person to change, `campaign: auto` (decision
 * 0105, said so it is seen) and `alert`, the one proposed for a required
 * field (lint `QR021`): the editor opens there and checks it as typed,
 * nothing saved until they save.
 */
export function withNewRule(yaml: string, field: string, alert?: string): WithNewRule {
  const id = freeId(yaml, field);
  const lines = yaml.replace(/\n+$/, "").split("\n");
  let at = lines.findIndex((l) => /^rules:\s*(\[\s*\])?\s*(#.*)?$/.test(l));
  if (at < 0) {
    lines.push("rules:");
    at = lines.length - 1;
  } else {
    lines[at] = "rules:";
  }
  const first = lines.slice(at + 1).find((l) => !blank(l));
  const pad = first?.trimStart().startsWith("-") ? " ".repeat(indent(first)) : "  ";
  let end = at + 1;
  for (let i = at + 1; i < lines.length; i++) {
    const l = lines[i];
    if (blank(l)) continue;
    if (indent(l) === 0 && !(pad === "" && l.startsWith("-"))) break;
    end = i + 1;
  }
  const rule = [
    `${pad}- id: ${id}`,
    `${pad}  field: ${field}`,
    `${pad}  check: required`,
    `${pad}  campaign: auto`,
    ...(alert?.trim() ? [`${pad}  alert: ${yamlText(alert.trim())}`] : []),
  ];
  lines.splice(end, 0, ...rule);
  return { yaml: lines.join("\n") + "\n", id, line: end + 1 };
}

/** A field's own rules file (decision 0044), if its name can be one. */
export function fieldFile(field: string): string | undefined {
  return /^[A-Za-z0-9_-]{1,64}$/.test(field) ? `${field}.yaml` : undefined;
}

/** The table's global rules (decision 0045): declarations and named rules, no rules. */
export const GLOBAL_FILE = "reglas_globales.yaml";

/**
 * A dataset's global rules as every dataset starts them (decision 0106),
 * the core's `rules_skeleton::global_skeleton`: the same sections in the
 * same order, empty, each said what it holds.
 */
export const globalSkeleton = (dataset: string) =>
  [
    `dataset: ${dataset}`,
    "",
    "# Lists of values the rules name (`in: { list: … }`).",
    "lists: {}",
    "",
    '# Fields computed from others against the cut: `Name: "expression"`.',
    "derived: {}",
    "",
    "# The quality dimensions measured per field (decision 0095).",
    "measures: {}",
    "",
    "# Other datasets the rules may read: `alias: { dataset: …, key: … }`.",
    "references: {}",
    "",
    "# Rules the files extend by name: `name: { check: …, … }`.",
    "named: {}",
    "",
  ].join("\n");

/**
 * A rules file `main` does not have yet, as it starts: the dataset and no
 * rules; the global rules, their skeleton.
 */
export const emptyFile = (dataset: string, file?: string) =>
  file === GLOBAL_FILE ? globalSkeleton(dataset) : `dataset: ${dataset}\nrules: []\n`;

/**
 * The rules editor on the field's own file (decision 0044), new if `main`
 * lacks it, with a rule for the field at its end (`?add=`), unsaved;
 * `extra` adds to the query (the map form's `from`).
 */
export function addRuleHref(
  dataset: string,
  field: string,
  extra: Record<string, string> = {},
): string | undefined {
  const file = fieldFile(field);
  if (!file) return undefined;
  const query = new URLSearchParams({ ...extra, add: field });
  return `/quality/rules/${encodeURIComponent(dataset)}/${encodeURIComponent(file)}?${query}`;
}
