import { createResource, createSignal, For, Show, type Component } from "solid-js";
import { t } from "./i18n";
import { notify, warn } from "./Notify";
import { Prop } from "./PropsTable";
import { codeNames, ownerCodesApi, validCodeName } from "./ownersDashboardApi";

/**
 * On the owners' directory's properties (decision 0112, amendment of
 * 2026-12-28): the names the field holding an owner code goes by in the
 * other tables. Registered once, here; the map form then proposes the
 * owners' dashboard link for a column so named, and proposes none while
 * nothing is registered. Whoever manages the directory changes them; others
 * read them. Shown only on the directory itself.
 */
export const OwnerCodesProp: Component<{ dataset: string }> = (props) => {
  const [codes, { mutate }] = createResource(() => ownerCodesApi.read().catch(() => undefined));
  const [text, setText] = createSignal<string | undefined>();
  const [busy, setBusy] = createSignal(false);
  const shown = () => {
    const c = codes.latest;
    return c && c.directory === props.dataset ? c : undefined;
  };
  const typed = () => text() ?? (shown()?.code_fields ?? []).join(", ");
  const names = () => codeNames(typed());
  const bad = () => names().filter((n) => !validCodeName(n));
  const changed = () => names().join(",") !== (shown()?.code_fields ?? []).join(",");
  const save = async () => {
    setBusy(true);
    try {
      const out = await ownerCodesApi.save(names());
      mutate(out);
      setText(undefined);
      notify(t("quality:ownerCodes.saved"));
    } catch {
      warn(t("quality:common.saveError"));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Show when={shown()}>
      {(c) => (
        <Prop name={t("quality:ownerCodes.title")}>
          <div class="qd-board" data-qd="owner-codes">
            <Show
              when={c().may_edit}
              fallback={
                <Show
                  when={c().code_fields.length > 0}
                  fallback={<span class="qd-hint">{t("quality:ownerCodes.none")}</span>}
                >
                  <For each={c().code_fields}>
                    {(n, i) => (
                      <>
                        <Show when={i() > 0}>, </Show>
                        <span class="qd-mono">{n}</span>
                      </>
                    )}
                  </For>
                </Show>
              }
            >
              <div class="qd-actions-inline">
                <input
                  class="qd-input qd-mono"
                  data-qd="owner-codes-input"
                  aria-label={t("quality:ownerCodes.title")}
                  placeholder={t("quality:ownerCodes.placeholder")}
                  value={typed()}
                  disabled={busy()}
                  onInput={(e) => setText(e.currentTarget.value)}
                />
                <button
                  type="button"
                  class="fk-btn fk-btn--sm fk-btn--primary"
                  data-qd="owner-codes-save"
                  disabled={busy() || !changed() || bad().length > 0}
                  onClick={() => void save()}
                >
                  {t("quality:common.save")}
                </button>
              </div>
              <Show when={bad().length > 0}>
                <small class="qd-error" role="alert">
                  {t("quality:ownerCodes.bad", { names: bad().join(", ") })}
                </small>
              </Show>
            </Show>
            <small class="qd-hint">
              {t(
                c().code_fields.length > 0
                  ? "quality:ownerCodes.hint"
                  : "quality:ownerCodes.hintNone",
              )}
            </small>
          </div>
        </Prop>
      )}
    </Show>
  );
};
