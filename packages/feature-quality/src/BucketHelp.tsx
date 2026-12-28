import { createResource, Show, type Component } from "solid-js";
import { may } from "./api";
import { who } from "./explorerCache";
import { t } from "./i18n";

/** The core's page where an administrator marks the lake's buckets. */
export const LAKE_SETTINGS = "/settings/lake";

/** The action that marks a lake's bucket (Settings → Lake, core). */
const MARKS = "admin:ManageMachines";

/**
 * Why a bucket may be missing from a list (decision 0114, data buckets):
 * only buckets an administrator marked are offered (`kind` `data`: as a
 * data bucket; `layers`: for layers). Who may mark them gets a link to
 * Settings → Lake; anyone else is told to ask an administrator. The
 * platform's internal buckets are never offered.
 */
export const BucketHelp: Component<{ kind: "data" | "layers" }> = (props) => {
  const [me] = createResource(who);
  return (
    <small class="qd-hint">
      {t(`quality:buckets.missing.${props.kind}`)}{" "}
      <Show when={may(me(), MARKS)} fallback={t("quality:buckets.askAdmin")}>
        <a href={LAKE_SETTINGS} target="_top">
          {t("quality:buckets.markIt")}
        </a>
      </Show>
    </small>
  );
};
