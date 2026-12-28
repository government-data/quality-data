import { createResource, Show, type Component } from "solid-js";
import { A } from "@solidjs/router";
import { may } from "./api";
import { who } from "./explorerCache";
import { t } from "./i18n";
import { addRuleHref, fieldFile } from "./newRule";

/** Lucide's `file-plus`: a rule added to the field's own file. */
export const RuleAddIcon: Component<{ size?: number }> = (props) => (
  <svg
    width={props.size ?? 14}
    height={props.size ?? 14}
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="2"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    <path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z" />
    <path d="M14 2v4a2 2 0 0 0 2 2h4" />
    <path d="M9 15h6" />
    <path d="M12 18v-6" />
  </svg>
);

/**
 * «Añadir regla» in a table's properties (decision 0111): the icon alone,
 * its words in its tooltip and label; for whoever may edit rules.
 */
export const AddRuleLink: Component<{ dataset: string; field: string }> = (props) => {
  const [me] = createResource(who);
  const href = () => addRuleHref(props.dataset, props.field);
  return (
    <Show when={href() && may(me(), "quality:EditRules")}>
      <A
        class="qd-rule-add"
        title={t("quality:explorer.addRule", { field: props.field })}
        aria-label={t("quality:explorer.addRule", { field: props.field })}
        href={href()!}
      >
        <RuleAddIcon />
      </A>
    </Show>
  );
};

/**
 * _+_ beside a field of the tree, for whoever may edit the rules: opens
 * the field's own rules file (decision 0044), new if `main` lacks it, with
 * a rule for it at its end (`?add=`); nothing is saved until it is saved
 * as a draft.
 */
export const AddRule: Component<{ dataset: string; field: string }> = (props) => {
  const [me] = createResource(who);
  const file = () => fieldFile(props.field);
  return (
    <Show when={file() && may(me(), "quality:EditRules")}>
      <A
        class="qd-tree-add"
        title={t("quality:explorer.addRule", { field: props.field })}
        aria-label={t("quality:explorer.addRule", { field: props.field })}
        href={`/quality/rules/${encodeURIComponent(props.dataset)}/${encodeURIComponent(file()!)}?add=${encodeURIComponent(props.field)}`}
      >
        +
      </A>
    </Show>
  );
};
