import { createResource, createSignal, For, Match, Show, Switch, type Component } from "solid-js";
import {
  failureOf,
  failureText,
  locationApi,
  placeFields,
  placeOf,
  PLACES,
  probeText,
  testedValues,
  withPlace,
  type Place,
} from "./filesLocation";
import { fieldHint, fieldLabel } from "./sources";
import { BucketHelp } from "./BucketHelp";
import { t } from "./i18n";

/**
 * Where a files source's raw files are (decision 0114, amendment of
 * 2026-12-22): uploaded to the platform, a data bucket of the lake (a
 * list of the buckets an administrator marked), or an S3-compatible store
 * with its access key (shown empty, kept unless written again). A test
 * lists the prefix once and says what is there, or why not.
 */
export const FilesLocation: Component<{
  source: string;
  values: Record<string, string>;
  stored: string[];
  onValues: (values: Record<string, string>) => void;
}> = (props) => {
  const place = () => placeOf(props.values);
  const [buckets] = createResource(
    () => place() === "lake",
    () => locationApi.dataBuckets(),
  );
  const [said, setSaid] = createSignal<{ ok: boolean; text: string }>();
  const [testing, setTesting] = createSignal(false);
  const set = (k: string, v: string) => props.onValues({ ...props.values, [k]: v });
  const test = async () => {
    setTesting(true);
    setSaid(undefined);
    const { fields, secrets } = testedValues(props.values);
    try {
      // A source not named yet is tested under a name no source may have.
      const name = props.source.trim() || TESTED_UNNAMED;
      const probe = await locationApi.test(name, fields, secrets);
      setSaid({ ok: true, text: probeText(probe, fields.prefix ?? "") });
    } catch (e) {
      setSaid({ ok: false, text: failureText(failureOf(e)) });
    } finally {
      setTesting(false);
    }
  };
  return (
    <fieldset class="qd-fieldset">
      <legend>{fieldLabel("location")}</legend>
      <For each={PLACES}>
        {(p: Place) => (
          <label class="qd-radio">
            <input
              type="radio"
              name="files-location"
              checked={place() === p}
              onChange={() => {
                setSaid(undefined);
                props.onValues(withPlace(props.values, p));
              }}
            />{" "}
            {t(`quality:sources.location.${p}`)}
          </label>
        )}
      </For>
      <small class="qd-hint">{t(`quality:sources.location.${place()}Hint`)}</small>
      <For each={placeFields(place())}>
        {(k) => (
          <Switch>
            <Match when={k === "bucket" && place() === "lake"}>
              <BucketPick
                buckets={buckets() ?? []}
                failed={!!buckets.error}
                value={props.values.bucket ?? ""}
                onPick={(b) => set("bucket", b)}
              />
            </Match>
            <Match when={k === "ca"}>
              <label class="qd-field">
                <span>{fieldLabel(k)}</span>
                <textarea
                  class="qd-mono"
                  rows={4}
                  value={props.values.ca ?? ""}
                  onInput={(e) => set("ca", e.currentTarget.value)}
                />
                <Show when={fieldHint(k)}>{(h) => <small>{h()}</small>}</Show>
              </label>
            </Match>
            <Match when>
              <LocationField
                field={k}
                value={props.values[k] ?? ""}
                kept={props.stored.includes(k)}
                onInput={(v) => set(k, v)}
              />
            </Match>
          </Switch>
        )}
      </For>
      <Show when={place() !== "landing"}>
        <div class="qd-actions qd-actions--start">
          <button
            type="button"
            class="fk-btn fk-btn--sm"
            disabled={testing() || !(props.values.bucket ?? "").trim()}
            onClick={() => void test()}
          >
            {testing() ? t("quality:sources.location.testing") : t("quality:sources.location.test")}
          </button>
        </div>
        <Show when={said()}>
          {(s) => <p class={s().ok ? "qd-hint" : "qd-error"}>{s().text}</p>}
        </Show>
      </Show>
    </fieldset>
  );
};

const SECRET = ["access_key", "secret_key"];

/** The name an unnamed source is tested under: never a source's (they start with a letter). */
const TESTED_UNNAMED = "_new";

const LocationField: Component<{
  field: string;
  value: string;
  kept: boolean;
  onInput: (v: string) => void;
}> = (props) => {
  const secret = () => SECRET.includes(props.field);
  const required = () => ["endpoint", "access_key", "secret_key"].includes(props.field);
  return (
    <label class="qd-field">
      <span>{fieldLabel(props.field) + (required() && !props.kept ? " *" : "")}</span>
      <input
        type={props.field === "secret_key" ? "password" : "text"}
        class={props.field === "prefix" || props.field === "bucket" ? "qd-mono" : undefined}
        autocomplete="off"
        value={secret() ? "" : props.value}
        onInput={(e) => props.onInput(e.currentTarget.value)}
      />
      <Show when={secret() && props.kept}>
        <small>{t("quality:sources.secretKept")}</small>
      </Show>
      <Show when={fieldHint(props.field)}>{(h) => <small>{h()}</small>}</Show>
    </label>
  );
};

const BucketPick: Component<{
  buckets: string[];
  failed: boolean;
  value: string;
  onPick: (b: string) => void;
}> = (props) => (
  <label class="qd-field">
    <span>{fieldLabel("bucket")} *</span>
    <select value={props.value} onChange={(e) => props.onPick(e.currentTarget.value)}>
      <option value="">{t("quality:sources.location.pickBucket")}</option>
      {/* A saved bucket no longer marked still shows, so the form says what is stored. */}
      <Show when={props.value && !props.buckets.includes(props.value)}>
        <option value={props.value}>{props.value}</option>
      </Show>
      <For each={props.buckets}>{(b) => <option value={b}>{b}</option>}</For>
    </select>
    <Show when={props.failed}>
      <small class="qd-error">{t("quality:sources.location.bucketsFailed")}</small>
    </Show>
    <Show when={!props.failed && props.buckets.length === 0}>
      <small>{t("quality:sources.location.noBuckets")}</small>
    </Show>
    <BucketHelp kind="data" />
  </label>
);
