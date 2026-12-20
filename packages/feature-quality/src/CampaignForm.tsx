import { createResource, For, Show, type Component, type JSX } from "solid-js";
import { OwnerPicker } from "./OwnerPicker";
import { Dropdown } from "./Dropdown";
import {
  OWNER_KINDS,
  DIMENSIONS,
  EVERY,
  GOAL_KINDS,
  listOf,
  refusalOf,
  type CampaignForm as Form,
} from "./campaigns";
import { QualityError } from "./apiCore";
import { t } from "./i18n";
import { campaignsApi } from "./campaignsApi";
import { notify, warn } from "./Notify";

export type Set = <K extends keyof Form>(key: K, value: Form[K]) => void;

export const Field: Component<{ label: string; children: JSX.Element; hint?: string }> = (
  props,
) => (
  <label class="qd-field">
    <span>{props.label}</span>
    {props.children}
    <Show when={props.hint}>
      <small class="qd-hint">{props.hint}</small>
    </Show>
  </label>
);

const Choice: Component<{
  label: string;
  value: string;
  options: readonly string[];
  text: (o: string) => string;
  onChange: (v: string) => void;
}> = (props) => (
  <Field label={props.label}>
    <Dropdown
      label={props.label}
      value={props.value}
      options={props.options.map((o) => ({ value: o, label: props.text(o) }))}
      onChange={props.onChange}
    />
  </Field>
);

/** An ⓘ that says `text` on hover or focus. */
const Tip: Component<{ text: string }> = (props) => (
  <span class="qd-tip" tabIndex={0} role="img" aria-label={props.text} data-tip={props.text}>
    ⓘ
  </span>
);

/** A set of checkboxes over `options`, `chosen` ticked. */
const Ticks: Component<{
  legend: string;
  /** What the legend's ⓘ says. */
  tip?: string;
  options: string[];
  chosen: string[];
  text?: (o: string) => string;
  onChange: (v: string[]) => void;
}> = (props) => (
  <fieldset class="qd-campaign-ticks">
    <legend>
      {props.legend}
      <Show when={props.tip}>{(tip) => <Tip text={tip()} />}</Show>
    </legend>
    <For each={props.options}>
      {(o) => (
        <label>
          <input
            type="checkbox"
            checked={props.chosen.includes(o)}
            onChange={(e) =>
              props.onChange(
                e.currentTarget.checked
                  ? [...props.chosen, o]
                  : props.chosen.filter((x) => x !== o),
              )
            }
          />{" "}
          {props.text ? props.text(o) : o}
        </label>
      )}
    </For>
  </fieldset>
);

/**
 * What it follows: its datasets' rules not marked `campaign: false`, of the
 * dimensions ticked (none: all; decision 0105); and whom: all, a group, a list.
 */
export const Scope: Component<{ f: Form; set: Set; datasets: string[] }> = (props) => {
  const [directory] = createResource(campaignsApi.directory);
  // The group stored stays offered even if the directory no longer has it.
  const groups = () => {
    const known = directory()?.groups ?? [];
    const stored = props.f.group.trim();
    return stored && !known.some((o) => o.group === stored)
      ? [{ group: stored, owners: 0 }, ...known]
      : known;
  };
  return (
    <>
      <Ticks
        legend={t("quality:campaigns.datasets")}
        options={props.datasets}
        chosen={props.f.datasets}
        onChange={(v) => props.set("datasets", v)}
      />
      <Ticks
        legend={t("quality:campaigns.dimensionsLegend")}
        options={[...DIMENSIONS]}
        chosen={props.f.dimensions}
        text={(o) => t(`quality:campaigns.dimension.${o}`)}
        onChange={(v) => props.set("dimensions", v)}
        tip={t("quality:campaigns.rulesHint")}
      />
      <Choice
        label={t("quality:campaigns.ownerKind")}
        value={props.f.ownerKind}
        options={OWNER_KINDS}
        text={(o) => t(`quality:campaigns.ownerKinds.${o}`)}
        onChange={(v) => props.set("ownerKind", v as Form["ownerKind"])}
      />
      <Show when={props.f.ownerKind === "group"}>
        <Field label={t("quality:campaigns.group")}>
          <Dropdown
            label={t("quality:campaigns.group")}
            value={props.f.group}
            placeholder={t("quality:campaigns.chooseGroup")}
            options={groups().map((o) => ({
              value: o.group,
              label: t("quality:campaigns.groupOption", { name: o.group, count: o.owners }),
            }))}
            onChange={(v) => props.set("group", v)}
          />
        </Field>
      </Show>
      <Show when={props.f.ownerKind === "list"}>
        <OwnerPicker
          directory={directory()?.owners ?? []}
          chosen={listOf(props.f.owners)}
          onChange={(codes) => props.set("owners", codes.join("\n"))}
        />
      </Show>
    </>
  );
};

/** When it runs, what it aims at, and how often it writes. */
export const When: Component<{ f: Form; set: Set }> = (props) => (
  <>
    <Field label={t("quality:campaigns.startsOn")}>
      <input
        type="date"
        value={props.f.startsOn}
        onInput={(e) => props.set("startsOn", e.currentTarget.value)}
      />
    </Field>
    <Field label={t("quality:campaigns.endsOn")}>
      <input
        type="date"
        value={props.f.endsOn}
        onInput={(e) => props.set("endsOn", e.currentTarget.value)}
      />
    </Field>
    <Choice
      label={t("quality:campaigns.goal")}
      value={props.f.goalKind}
      options={GOAL_KINDS}
      text={(o) => t(`quality:campaigns.goals.${o}`)}
      onChange={(v) => props.set("goalKind", v as Form["goalKind"])}
    />
    <Field label={t("quality:campaigns.target")}>
      <input
        inputmode="decimal"
        value={props.f.target}
        onInput={(e) => props.set("target", e.currentTarget.value)}
      />
    </Field>
    <Choice
      label={t("quality:campaigns.every")}
      value={props.f.every}
      options={EVERY}
      text={(o) => t(`quality:campaigns.everys.${o}`)}
      onChange={(v) => props.set("every", v as Form["every"])}
    />
    <Show when={props.f.every === "weekly"}>
      <Field label={t("quality:campaigns.weeks")}>
        <input
          inputmode="numeric"
          value={props.f.weeks}
          onInput={(e) => props.set("weeks", e.currentTarget.value)}
        />
      </Field>
      <Choice
        label={t("quality:campaigns.weekday")}
        value={props.f.weekday}
        options={["1", "2", "3", "4", "5", "6", "7"]}
        text={(o) => t(`quality:campaigns.weekdays.${o}`)}
        onChange={(v) => props.set("weekday", v)}
      />
    </Show>
    <Field label={t("quality:campaigns.time")} hint={props.f.timezone}>
      <input
        type="time"
        value={props.f.time}
        onInput={(e) => props.set("time", e.currentTarget.value)}
      />
    </Field>
    <label>
      <input
        type="checkbox"
        checked={props.f.afterCut}
        onChange={(e) => props.set("afterCut", e.currentTarget.checked)}
      />{" "}
      {t("quality:campaigns.afterCut")}
    </label>
    <label>
      <input
        type="checkbox"
        checked={props.f.reminder}
        onChange={(e) => props.set("reminder", e.currentTarget.checked)}
      />{" "}
      {t("quality:campaigns.reminder")}
    </label>
    <Show when={props.f.reminder}>
      <Field label={t("quality:campaigns.reminderDays")}>
        <input
          inputmode="numeric"
          value={props.f.reminderDays}
          onInput={(e) => props.set("reminderDays", e.currentTarget.value)}
        />
      </Field>
    </Show>
  </>
);

/** A refusal of the API as a warning: its field, or that it failed. */
export function refused(err: unknown) {
  const code = err instanceof QualityError ? refusalOf(err.body) : undefined;
  if (code) warn(t(`quality:campaigns.refusal.${code}`));
  else notify(t("quality:common.loadError"), true);
}
