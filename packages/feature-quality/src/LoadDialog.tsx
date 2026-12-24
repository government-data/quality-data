import { createSignal, For, Show, type Component } from "solid-js";
import { Modal, toast } from "@knime-orchestador/feature-kit/ui";
import { editsApi, QualityError, type DatasetOut } from "./api";
import { mappingsChanged } from "./explorerCache";
import { t } from "./i18n";

const STRATEGIES = ["snapshot", "replace", "incremental", "upsert", "cdc"] as const;
type Strategy = (typeof STRATEGIES)[number];

/** Engines whose own engine reads fingerprints and change logs. */
const LOGGED = ["sqlserver", "postgres"];

/** An incremental load's window when the mapping has none: a year. */
export const DEFAULT_WINDOW_DAYS = 365;
/** The longest window, ten years (the mapping's check). */
const MAX_WINDOW_DAYS = 3660;

/** Why the load was not changed: the API's refusals the dialog words. */
const REFUSALS = [
  "strategy",
  "load",
  "needs_window",
  "window_field",
  "window_days",
  "no_source",
  "mapping",
];

/** Why the load was not changed, in words. */
function refusal(err: unknown): string {
  const body =
    err instanceof QualityError ? (err.body as Record<string, string> | undefined) : undefined;
  if (body?.error && REFUSALS.includes(body.error))
    return t(`quality:loadDialog.refused.${body.error}`);
  return t("quality:common.saveError");
}

/** The dialog's fields, read from the dataset's load as saved. */
function loadForm(dataset: DatasetOut, driver: string | undefined) {
  const load = dataset.load;
  const [strategy, setStrategy] = createSignal<Strategy>(
    (STRATEGIES as readonly string[]).includes(load.strategy)
      ? (load.strategy as Strategy)
      : "snapshot",
  );
  const [by, setBy] = createSignal<"date" | "version">(load.version ? "version" : "date");
  const dates = () => dataset.fields.filter((f) => f.date).map((f) => f.field);
  const [field, setField] = createSignal(load.field ?? dates()[0] ?? "");
  const [windowField, setWindowField] = createSignal(
    dataset.window_field ?? load.field ?? dates()[0] ?? "",
  );
  const [windowDays, setWindowDays] = createSignal(dataset.window_days ?? DEFAULT_WINDOW_DAYS);
  const [version, setVersion] = createSignal(load.version ?? "");
  const [overlap, setOverlap] = createSignal(load.overlap_days ?? 0);
  const [corrections, setCorrections] = createSignal(load.corrections ?? "reversal");
  const [reload, setReload] = createSignal(load.reload ?? "");
  const [refused, setRefused] = createSignal<string>();
  const [busy, setBusy] = createSignal(false);
  const logged = () => !driver || LOGGED.includes(driver);
  // A files source's incremental load adds every new file whole: no date
  // window, overlap or corrections (decision 0114, amendment of 2026-12-24).
  const files = driver === "files";
  const windowed = () =>
    dates().includes(windowField()) && windowDays() >= 1 && windowDays() <= MAX_WINDOW_DAYS;
  const takesOverlap = () =>
    !files && (strategy() === "incremental" || (strategy() === "upsert" && by() === "date"));
  const takesReload = () => ["incremental", "upsert", "cdc"].includes(strategy());
  const ready = () => {
    switch (strategy()) {
      case "incremental":
        return files || (windowed() && (corrections() !== "fingerprint" || logged()));
      case "upsert":
        return by() === "date" ? field() !== "" : version().trim() !== "";
      case "cdc":
        return logged();
      default:
        return true;
    }
  };
  return {
    strategy,
    setStrategy,
    by,
    setBy,
    dates,
    field,
    setField,
    windowField,
    setWindowField,
    windowDays,
    setWindowDays,
    version,
    setVersion,
    overlap,
    setOverlap,
    corrections,
    setCorrections,
    reload,
    setReload,
    refused,
    setRefused,
    busy,
    setBusy,
    logged,
    files,
    windowed,
    takesOverlap,
    takesReload,
    ready,
  };
}

type LoadForm = ReturnType<typeof loadForm>;

/** An upsert's key: a date field, or a version column. */
const UpsertKey: Component<{ f: LoadForm }> = (props) => {
  const { by, setBy, dates, field, setField, version, setVersion } = props.f;
  return (
    <>
      <fieldset class="qd-field">
        <legend>{t("quality:loadDialog.by")}</legend>
        <label>
          <input type="radio" name="by" checked={by() === "date"} onChange={() => setBy("date")} />{" "}
          {t("quality:loadDialog.byDate")}
        </label>{" "}
        <label>
          <input
            type="radio"
            name="by"
            checked={by() === "version"}
            onChange={() => setBy("version")}
          />{" "}
          {t("quality:loadDialog.byVersion")}
        </label>
      </fieldset>
      <Show
        when={by() === "date"}
        fallback={
          <label class="qd-field">
            <span>{t("quality:loadDialog.version")}</span>
            <input
              class="qd-mono"
              autocomplete="off"
              value={version()}
              onInput={(e) => setVersion(e.currentTarget.value)}
            />
            <small>{t("quality:loadDialog.versionHint")}</small>
          </label>
        }
      >
        <label class="qd-field">
          <span>{t("quality:loadDialog.field")}</span>
          <select value={field()} onChange={(e) => setField(e.currentTarget.value)}>
            <For each={dates()}>{(f) => <option value={f}>{f}</option>}</For>
          </select>
          <Show when={!dates().length}>
            <small class="qd-error">{t("quality:loadDialog.noDates")}</small>
          </Show>
        </label>
      </Show>
    </>
  );
};

/**
 * An incremental load's date window (`from.window`): the date field and
 * the days before each cut it reads and evaluates.
 */
const WindowFields: Component<{ f: LoadForm }> = (props) => {
  const { dates, windowField, setWindowField, windowDays, setWindowDays } = props.f;
  return (
    <Show
      when={dates().length}
      fallback={<p class="qd-error">{t("quality:loadDialog.windowNoDates")}</p>}
    >
      <label class="qd-field">
        <span>{t("quality:loadDialog.window")}</span>
        <select
          name="window-field"
          value={windowField()}
          onChange={(e) => setWindowField(e.currentTarget.value)}
        >
          <For each={dates()}>{(f) => <option value={f}>{f}</option>}</For>
        </select>
      </label>
      <label class="qd-field">
        <span>{t("quality:loadDialog.windowDays")}</span>
        <input
          type="number"
          name="window-days"
          min="1"
          max={MAX_WINDOW_DAYS}
          value={windowDays()}
          onInput={(e) => setWindowDays(Math.trunc(Number(e.currentTarget.value) || 0))}
        />
        <small>{t("quality:loadDialog.windowHint")}</small>
      </label>
    </Show>
  );
};

/** What the chosen strategy takes besides: overlap, corrections, reload. */
const LoadOptions: Component<{ f: LoadForm }> = (props) => {
  const { strategy, overlap, setOverlap, corrections, setCorrections, reload, setReload } = props.f;
  const { logged, takesOverlap, takesReload } = props.f;
  return (
    <>
      <Show when={takesOverlap()}>
        <label class="qd-field">
          <span>{t("quality:loadDialog.overlap")}</span>
          <input
            type="number"
            min="0"
            max="31"
            value={overlap()}
            onInput={(e) =>
              setOverlap(Math.max(0, Math.min(31, Number(e.currentTarget.value) || 0)))
            }
          />
          <small>{t("quality:loadDialog.overlapHint")}</small>
        </label>
      </Show>
      <Show when={strategy() === "incremental" && !props.f.files}>
        <label class="qd-field">
          <span>{t("quality:loadDialog.corrections")}</span>
          <select value={corrections()} onChange={(e) => setCorrections(e.currentTarget.value)}>
            <option value="reversal">{t("quality:loadDialog.reversal")}</option>
            <option value="fingerprint" disabled={!logged()}>
              {t("quality:loadDialog.fingerprint")}
            </option>
          </select>
          <small>{t(`quality:loadDialog.correctionsHelp.${corrections()}`)}</small>
        </label>
      </Show>
      <Show when={takesReload()}>
        <label class="qd-field">
          <span>{t("quality:loadDialog.reload")}</span>
          <select value={reload()} onChange={(e) => setReload(e.currentTarget.value)}>
            <option value="">{t("quality:loadDialog.reloadNever")}</option>
            <option value="weekly">{t("quality:loadDialog.reloadWeekly")}</option>
            <option value="monthly">{t("quality:loadDialog.reloadMonthly")}</option>
          </select>
          <small>{t("quality:loadDialog.reloadHint")}</small>
        </label>
      </Show>
    </>
  );
};

/**
 * How each cut loads a dataset (decision 0109), changed by whoever may
 * manage it: the strategy and the options it takes, saved as its
 * mapping's `from.load` on `main`. Change tracking and fingerprints are
 * offered on SQL Server and PostgreSQL only.
 */
export const LoadDialog: Component<{
  dataset: DatasetOut;
  driver?: string;
  onClose: () => void;
  onSaved: () => void;
}> = (props) => {
  const f = loadForm(props.dataset, props.driver);
  const { strategy, setStrategy, by, field, version, overlap, corrections, reload } = f;
  const { setRefused, setBusy, logged, takesOverlap, takesReload } = f;

  const save = async (e: Event) => {
    e.preventDefault();
    setRefused(undefined);
    setBusy(true);
    const s = strategy();
    try {
      await editsApi.changeLoad(props.dataset.name, {
        strategy: s,
        field: s === "upsert" && by() === "date" ? field() : null,
        version: s === "upsert" && by() === "version" ? version().trim() : null,
        overlap_days: takesOverlap() ? overlap() : null,
        corrections: s === "incremental" && !f.files ? corrections() : null,
        reload: takesReload() && reload() ? reload() : null,
        window:
          s === "incremental" && !f.files ? { field: f.windowField(), days: f.windowDays() } : null,
      });
      toast("info", t("quality:loadDialog.saved", { dataset: props.dataset.name }));
      mappingsChanged();
      props.onSaved();
      props.onClose();
    } catch (err) {
      setRefused(refusal(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      open
      title={t("quality:loadDialog.title", { dataset: props.dataset.name })}
      onClose={props.onClose}
    >
      <form class="qd-form" onSubmit={(e) => void save(e)}>
        <label class="qd-field">
          <span>{t("quality:loadDialog.strategy")}</span>
          <select
            value={strategy()}
            onChange={(e) => setStrategy(e.currentTarget.value as Strategy)}
          >
            <For each={STRATEGIES}>
              {(s) => (
                <option value={s} disabled={s === "cdc" && !logged()}>
                  {t(`quality:loadDialog.names.${s}`)}
                </option>
              )}
            </For>
          </select>
          <small>{t(`quality:loadDialog.help.${strategy()}`)}</small>
        </label>
        <Show when={strategy() === "incremental" && !f.files}>
          <WindowFields f={f} />
        </Show>
        <Show when={strategy() === "incremental" && f.files}>
          <p class="qd-hint">{t("quality:loadDialog.filesIncremental")}</p>
        </Show>
        <Show when={strategy() === "upsert"}>
          <UpsertKey f={f} />
        </Show>
        <LoadOptions f={f} />
        <Show when={strategy() === "cdc"}>
          <p class="qd-hint">{t("quality:loadDialog.cdcNeeds")}</p>
        </Show>
        <Show when={!logged() && ["cdc", "incremental"].includes(strategy())}>
          <p class="qd-hint">{t("quality:loadDialog.notLogged", { driver: props.driver ?? "" })}</p>
        </Show>
        <p class="qd-hint">{t("quality:loadDialog.onMain")}</p>
        <Show when={f.refused()}>{(text) => <p class="qd-error">{text()}</p>}</Show>
        <div class="qd-actions">
          <button type="button" class="fk-btn" onClick={props.onClose}>
            {t("quality:common.cancel")}
          </button>
          <button type="submit" class="fk-btn fk-btn--primary" disabled={!f.ready() || f.busy()}>
            {t("quality:loadDialog.submit")}
          </button>
        </div>
      </form>
    </Modal>
  );
};
