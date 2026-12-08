import { createSignal, For, Show, type Component } from "solid-js";
import { Status } from "@knime-orchestador/feature-kit/ui";
import { dayPlus, MAX_DAYS, problem, REASON_MAX, type DelegationForm } from "./advisorPeople";
import { advisorsApi, type AdvisorPerson, type Delegation } from "./advisorsApi";
import { t } from "./i18n";

export const today = () => new Date().toISOString().slice(0, 10);

const tone = (state: string) =>
  state === "live" ? "good" : state === "revoked" ? "critical" : "neutral";

/** Runs an API call with the page busy; true when it went through. */
export type Act = (call: () => Promise<unknown>, done: string) => Promise<boolean>;

/**
 * A new delegation: an advisor's code, the person it goes to, until when
 * and why, checked as the API checks it before it is sent.
 */
export const DelegationFormView: Component<{
  people: AdvisorPerson[];
  codes: Set<string>;
  busy: boolean;
  act: Act;
}> = (props) => {
  const empty: DelegationForm = { advisor: "", delegate: "", until: "", reason: "" };
  const [form, setForm] = createSignal<DelegationForm>(empty);
  const wrong = () => problem(form(), today(), props.people, props.codes);
  const set = (key: keyof DelegationForm, value: string) => setForm({ ...form(), [key]: value });
  const delegate = async () => {
    const f = form();
    const ok = await props.act(
      () =>
        advisorsApi.delegate({
          advisor: f.advisor.trim(),
          delegate: f.delegate,
          until: f.until,
          reason: f.reason.trim(),
        }),
      "quality:advisorPeople.delegated",
    );
    if (ok) setForm(empty);
  };
  return (
    <form
      class="qd-form"
      onSubmit={(e) => {
        e.preventDefault();
        if (!wrong()) void delegate();
      }}
    >
      <label class="qd-field">
        <span>{t("quality:advisorPeople.code")}</span>
        <input
          class="qd-input"
          list="qd-advisor-codes"
          value={form().advisor}
          onInput={(e) => set("advisor", e.currentTarget.value)}
        />
      </label>
      <label class="qd-field">
        <span>{t("quality:advisorPeople.delegate")}</span>
        <select value={form().delegate} onChange={(e) => set("delegate", e.currentTarget.value)}>
          <option value="">{t("quality:advisorPeople.choose")}</option>
          <For each={props.people}>{(p) => <option value={p.account}>{p.email}</option>}</For>
        </select>
      </label>
      <label class="qd-field">
        <span>{t("quality:advisorPeople.until")}</span>
        <input
          type="date"
          class="qd-input"
          min={today()}
          max={dayPlus(today(), MAX_DAYS)}
          value={form().until}
          onInput={(e) => set("until", e.currentTarget.value)}
        />
      </label>
      <label class="qd-field">
        <span>{t("quality:advisorPeople.reason")}</span>
        <textarea
          rows={2}
          maxLength={REASON_MAX}
          value={form().reason}
          onInput={(e) => set("reason", e.currentTarget.value)}
        />
      </label>
      <Show when={wrong() && form() !== empty}>
        <small class="qd-hint">{t(`quality:advisorPeople.problem.${wrong()}`)}</small>
      </Show>
      <div class="qd-actions">
        <button type="submit" class="fk-btn fk-btn--primary" disabled={props.busy || !!wrong()}>
          {t("quality:advisorPeople.delegateAction")}
        </button>
      </div>
    </form>
  );
};

/** The delegations made, a live one with _Revocar_. */
export const DelegationsTable: Component<{
  delegations: Delegation[];
  emailOf: (account: string) => string;
  busy: boolean;
  act: Act;
}> = (props) => (
  <Show
    when={props.delegations.length}
    fallback={<p class="qd-hint">{t("quality:advisorPeople.noDelegations")}</p>}
  >
    <div class="qd-table-wrap">
      <table class="table qd-table">
        <thead>
          <tr>
            <th>{t("quality:advisorPeople.code")}</th>
            <th>{t("quality:advisorPeople.delegate")}</th>
            <th>{t("quality:advisorPeople.until")}</th>
            <th>{t("quality:advisorPeople.reason")}</th>
            <th>{t("quality:advisorPeople.state")}</th>
            <th />
          </tr>
        </thead>
        <tbody>
          <For each={props.delegations}>
            {(d) => (
              <tr>
                <td class="qd-mono">{d.advisor}</td>
                <td>{props.emailOf(d.delegate)}</td>
                <td>{d.until}</td>
                <td>{d.reason}</td>
                <td>
                  <Status
                    tone={tone(d.state)}
                    label={t(`quality:advisorPeople.states.${d.state}`)}
                  />
                </td>
                <td>
                  <Show when={d.state === "live"}>
                    <button
                      type="button"
                      class="fk-btn fk-btn--danger"
                      disabled={props.busy}
                      onClick={() =>
                        void props.act(
                          () => advisorsApi.revoke(d.id),
                          "quality:advisorPeople.revoked",
                        )
                      }
                    >
                      {t("quality:advisorPeople.revoke")}
                    </button>
                  </Show>
                </td>
              </tr>
            )}
          </For>
        </tbody>
      </table>
    </div>
  </Show>
);
