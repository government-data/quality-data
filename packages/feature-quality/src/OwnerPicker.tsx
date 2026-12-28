import { createMemo, createSignal, For, Show, type Component } from "solid-js";
import { matching, type DirectoryOwner } from "./campaigns";
import { t } from "./i18n";

/** The most rows the list draws at once; the filter narrows the rest. */
const SHOWN = 200;

/**
 * The owners of a campaign's list (decision 0098), ticked from the
 * owners' directory: filtered by code or group, the chosen counted,
 * the visible ones chosen at once. A code no longer in the directory stays
 * chosen and listed first, so it is seen and can be removed.
 */
export const OwnerPicker: Component<{
  directory: DirectoryOwner[];
  chosen: string[];
  onChange: (codes: string[]) => void;
}> = (props) => {
  const [query, setQuery] = createSignal("");
  const all = createMemo(() => {
    const known = new Set(props.directory.map((a) => a.code));
    const gone = props.chosen
      .filter((c) => !known.has(c))
      .map((code) => ({ code, group: null, active: false }));
    return [...gone, ...props.directory];
  });
  const shown = createMemo(() => matching(all(), query()));
  const chosen = createMemo(() => new Set(props.chosen));
  const toggle = (code: string, on: boolean) =>
    props.onChange(on ? [...props.chosen, code] : props.chosen.filter((c) => c !== code));
  const chooseShown = () =>
    props.onChange([...new Set([...props.chosen, ...shown().map((a) => a.code)])]);
  return (
    <fieldset class="qd-owner-picker">
      <legend>{t("quality:campaigns.owners")}</legend>
      <div class="qd-owner-picker__bar">
        <input
          type="search"
          placeholder={t("quality:campaigns.ownerFilter")}
          aria-label={t("quality:campaigns.ownerFilter")}
          value={query()}
          onInput={(e) => setQuery(e.currentTarget.value)}
        />
        <span class="qd-hint">
          {t("quality:campaigns.ownersChosen", { count: props.chosen.length })}
        </span>
        <button type="button" class="fk-btn fk-btn--sm" onClick={chooseShown}>
          {t("quality:campaigns.chooseShown", { count: shown().length })}
        </button>
        <button type="button" class="fk-btn fk-btn--sm" onClick={() => props.onChange([])}>
          {t("quality:campaigns.chooseNone")}
        </button>
      </div>
      <div class="qd-owner-picker__list">
        <For each={shown().slice(0, SHOWN)}>
          {(a) => (
            <label classList={{ "qd-owner-picker__inactive": !a.active }}>
              <input
                type="checkbox"
                checked={chosen().has(a.code)}
                onChange={(e) => toggle(a.code, e.currentTarget.checked)}
              />{" "}
              <span class="qd-mono">{a.code}</span>
              <Show when={a.group}>
                <span class="qd-hint"> · {t("quality:campaigns.groupOf", { code: a.group })}</span>
              </Show>
              <Show when={!a.active}>
                <span class="qd-hint"> · {t("quality:campaigns.inactive")}</span>
              </Show>
            </label>
          )}
        </For>
        <Show when={shown().length > SHOWN}>
          <p class="qd-hint">
            {t("quality:campaigns.moreOwners", { count: shown().length - SHOWN })}
          </p>
        </Show>
        <Show when={!shown().length}>
          <p class="qd-hint">{t("quality:campaigns.noOwners")}</p>
        </Show>
      </div>
    </fieldset>
  );
};
