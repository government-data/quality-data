import { createSignal, For, onMount, Show, type Component } from "solid-js";
import {
  failureOf,
  failureText,
  lastLines,
  locationApi,
  whereText,
  type ListingOut,
} from "./filesLocation";
import { t } from "./i18n";

/**
 * A files source over a bucket in its files dialog (decision 0114,
 * amendment of 2026-12-22): where its files are read from, whether it
 * waits for its bucket to be marked as a data bucket, its newest listing
 * (new, changed, gone, back, skipped) and, for who manages it, a listing
 * now (at once when it was never listed). Nothing is uploaded to such a
 * source.
 */
export const BucketListing: Component<{
  source: string;
  listing: ListingOut;
  manages: boolean;
  onListed: () => void;
}> = (props) => {
  const [busy, setBusy] = createSignal(false);
  const [failed, setFailed] = createSignal<string>();
  const listNow = async () => {
    setBusy(true);
    setFailed(undefined);
    try {
      await locationApi.listNow(props.source);
      props.onListed();
    } catch (e) {
      setFailed(failureText(failureOf(e)));
    } finally {
      setBusy(false);
    }
  };
  // Never listed: listed now, once (its files are known only from a listing).
  onMount(() => {
    if (props.manages && !props.listing.last && !props.listing.waiting) void listNow();
  });
  return (
    <section class="qd-files-bucket">
      <h3>{t("quality:files.bucket.title")}</h3>
      <p>{whereText(props.listing)}</p>
      <Show when={props.listing.waiting}>
        <p class="qd-files-warning">
          {t("quality:files.bucket.waiting", { bucket: props.listing.bucket ?? "" })}
        </p>
      </Show>
      <For each={lastLines(props.listing.last, props.listing)}>
        {(line) => <p class="qd-hint">{line}</p>}
      </For>
      <p class="qd-hint">{t("quality:files.bucket.noUpload")}</p>
      <Show when={props.manages}>
        <button
          type="button"
          class="fk-btn fk-btn--sm"
          disabled={busy()}
          onClick={() => void listNow()}
        >
          {busy() ? t("quality:files.bucket.listing") : t("quality:files.bucket.listNow")}
        </button>
      </Show>
      <Show when={failed()}>{(why) => <p class="qd-error">{why()}</p>}</Show>
    </section>
  );
};
