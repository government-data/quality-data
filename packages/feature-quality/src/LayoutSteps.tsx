import { For, Match, Switch, type Component } from "solid-js";
import { t } from "./i18n";
import {
  mapText,
  newStep,
  readMapText,
  STEP_KINDS,
  stepKind,
  type Step,
  type StepKind,
} from "./layoutModel";

const num = (v: string, fallback: number) => {
  const n = Number.parseInt(v, 10);
  return Number.isFinite(n) ? n : fallback;
};

/** `pad_left`'s width and fill character. */
const PadOptions: Component<{
  width: unknown;
  fill: unknown;
  put: (k: string, v: unknown) => void;
}> = (props) => (
  <>
    <input
      type="number"
      min="1"
      max="1000"
      size="3"
      aria-label={t("quality:files.layout.padWidth")}
      title={t("quality:files.layout.padWidth")}
      value={String(props.width ?? 2)}
      onChange={(e) => props.put("width", num(e.currentTarget.value, 2))}
    />
    <input
      size="1"
      maxLength={1}
      aria-label={t("quality:files.layout.padChar")}
      title={t("quality:files.layout.padChar")}
      value={String(props.fill ?? "0")}
      onInput={(e) => props.put("char", e.currentTarget.value || "0")}
    />
  </>
);

/** One step's options. */
const StepOptions: Component<{
  step: Step;
  earlier: string[];
  onChange: (s: Step) => void;
}> = (props) => {
  const s = () => props.step as Record<string, Record<string, unknown>>;
  const at = (k: string) => s()[stepKind(props.step)]?.[k];
  const put = (k: string, v: unknown) => {
    const kind = stepKind(props.step);
    props.onChange({ [kind]: { ...s()[kind], [k]: v } } as Step);
  };
  return (
    <Switch>
      <Match when={stepKind(props.step) === "slice"}>
        <input
          type="number"
          size="3"
          aria-label={t("quality:files.layout.start")}
          value={String(at("start") ?? 1)}
          onChange={(e) => put("start", num(e.currentTarget.value, 1))}
        />
        –
        <input
          type="number"
          size="3"
          aria-label={t("quality:files.layout.end")}
          value={String(at("end") ?? "")}
          onChange={(e) =>
            put("end", e.currentTarget.value === "" ? null : num(e.currentTarget.value, 1))
          }
        />
      </Match>
      <Match when={stepKind(props.step) === "pad_left"}>
        <PadOptions width={at("width")} fill={at("char")} put={put} />
      </Match>
      <Match when={stepKind(props.step) === "split"}>
        <input
          size="2"
          aria-label={t("quality:files.separator")}
          value={String(at("separator") ?? "")}
          onInput={(e) => put("separator", e.currentTarget.value)}
        />
        <input
          type="number"
          min="1"
          size="2"
          aria-label={t("quality:files.layout.part")}
          value={String(at("index") ?? 1)}
          onChange={(e) => put("index", num(e.currentTarget.value, 1))}
        />
      </Match>
      <Match when={stepKind(props.step) === "concat"}>
        <select
          multiple
          aria-label={t("quality:files.layout.columns")}
          onChange={(e) =>
            put(
              "columns",
              [...e.currentTarget.selectedOptions].map((o) => o.value),
            )
          }
        >
          <For each={props.earlier}>
            {(n) => (
              <option value={n} selected={((at("columns") as string[]) ?? []).includes(n)}>
                {n}
              </option>
            )}
          </For>
        </select>
        <input
          size="2"
          aria-label={t("quality:files.separator")}
          value={String(at("separator") ?? "")}
          onInput={(e) => put("separator", e.currentTarget.value)}
        />
      </Match>
      <Match when={stepKind(props.step) === "map"}>
        <input
          size="24"
          placeholder="A=uno; B=dos"
          aria-label={t("quality:files.layout.values")}
          value={mapText((at("values") as Record<string, string>) ?? {})}
          onChange={(e) => put("values", readMapText(e.currentTarget.value))}
        />
        <input
          size="8"
          placeholder={t("quality:files.layout.default")}
          aria-label={t("quality:files.layout.default")}
          value={String(at("default") ?? "")}
          onInput={(e) => put("default", e.currentTarget.value || null)}
        />
      </Match>
      <Match when={stepKind(props.step) === "constant"}>
        <input
          size="10"
          aria-label={t("quality:files.layout.value")}
          value={String(at("value") ?? "")}
          onInput={(e) => put("value", e.currentTarget.value)}
        />
      </Match>
    </Switch>
  );
};

/**
 * A column's steps, run in order on its text before its type reads it:
 * each with its kind and options, removable; one more added at the end.
 */
export const Steps: Component<{
  steps: Step[];
  earlier: string[];
  onChange: (steps: Step[]) => void;
}> = (props) => (
  <div class="qd-steps">
    <For each={props.steps}>
      {(s, i) => (
        <span class="qd-pill qd-step">
          {t(`quality:files.steps.${stepKind(s)}`)}{" "}
          <StepOptions
            step={s}
            earlier={props.earlier}
            onChange={(n) => props.onChange(props.steps.map((x, j) => (j === i() ? n : x)))}
          />{" "}
          <button
            type="button"
            class="fk-btn fk-btn--ghost"
            aria-label={t("quality:files.layout.removeStep")}
            onClick={() => props.onChange(props.steps.filter((_, j) => j !== i()))}
          >
            ×
          </button>
        </span>
      )}
    </For>
    <select
      aria-label={t("quality:files.layout.addStep")}
      value=""
      onChange={(e) => {
        const k = e.currentTarget.value as StepKind;
        e.currentTarget.value = "";
        if (k) props.onChange([...props.steps, newStep(k)]);
      }}
    >
      <option value="">{t("quality:files.layout.addStep")}</option>
      <For each={STEP_KINDS}>
        {(k) => <option value={k}>{t(`quality:files.steps.${k}`)}</option>}
      </For>
    </select>
  </div>
);
