import { For, Show, type Component } from "solid-js";
import { t } from "../i18n";
import type { ProposalOut } from "./api";
import { bucketFor, bucketNotLayers } from "./newTable";
import { BucketHelp } from "../BucketHelp";

/**
 * Where the dataset's layers go (decision 0114, layers per bucket):
 * `qd-lake` or a data bucket marked for layers, chosen once; fixed when the
 * files source reads a data bucket or a dataset of that name lives in one.
 */
export const BucketChoice: Component<{
  p: ProposalOut;
  bucket: string;
  set: (bucket: string) => void;
}> = (props) => {
  const label = (b: string) => (b === "qd-lake" ? t("quality:mapForm.bucketPlatform") : b);
  return (
    <Show
      when={props.p.buckets.length > 1 || props.p.bucket_only}
      fallback={
        <p class="qd-field">
          <span>{t("quality:mapForm.bucket")}</span> <span class="qd-mono">{label("qd-lake")}</span>
          <br />
          <BucketHelp kind="layers" />
        </p>
      }
    >
      <label class="qd-field">
        <span>{t("quality:mapForm.bucket")}</span>
        <select
          value={bucketFor(props.p, props.bucket)}
          disabled={!!props.p.bucket_only}
          onChange={(e) => props.set(e.currentTarget.value)}
        >
          <Show
            when={props.p.bucket_only}
            fallback={
              <For each={props.p.buckets}>{(b) => <option value={b}>{label(b)}</option>}</For>
            }
          >
            {(only) => <option value={only()}>{label(only())}</option>}
          </Show>
        </select>
        <small>
          {props.p.bucket_only ? t("quality:mapForm.bucketFixed") : t("quality:mapForm.bucketHint")}
        </small>
        <Show when={bucketNotLayers(props.p)}>
          {(b) => (
            <span class="qd-files-warning" role="alert">
              {t("quality:mapForm.bucketOnlyNotLayers", { bucket: b() })}{" "}
              <BucketHelp kind="layers" />
            </span>
          )}
        </Show>
        <Show when={!props.p.bucket_only}>
          <BucketHelp kind="layers" />
        </Show>
      </label>
    </Show>
  );
};
