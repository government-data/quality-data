import { createMemo, createResource, createSignal, For, Show, type Component } from "solid-js";
import { Status } from "@knime-orchestador/feature-kit/ui";
import { QualityError } from "./apiCore";
import { dayPlus, found, MAX_DAYS, problem, REASON_MAX, type DelegationForm } from "./advisorPeople";
import { advisorsApi, type AdvisorPerson, type Delegation } from "./advisorsApi";
import { refusalOf } from "./campaigns";
import { t } from "./i18n";
import { LoadFailed, notify, warn } from "./Notify";

function refused(err: unknown) {
  const code = err instanceof QualityError ? refusalOf(err.body) : undefined;
  if (code) warn(t(`quality:advisorPeople.refusal.${code}`));
  else notify(t("quality:common.loadError"), true);
}

const today = () => new Date().toISOString().slice(0, 10);

const tone = (state: string) =>
  state === "live" ? "good" : state === "revoked" ? "critical" : "neutral";

/**
 * One person's link: the code shown with where it comes from; _Vincular_
 * sets a code by hand (it wins over the e-mail match), _Volver al
 * correo_ removes that and links by e-mail again.
 */
const PersonRow: Component<{ p: AdvisorPerson; onChanged: () => void }> = (props) => {
  const [editing, setEditing] = createSignal(false);
  const [code, setCode] = createSignal(props.p.advisor ?? "");
  const [busy, setBusy] = createSignal(false);
  const run = async (call: () => Promise<unknown>, done: string) => {
    setBusy(true);
    try {
      await call();
      notify(t(done));
      setEditing(false);
      props.onChanged();
    } catch (err) {
      refused(err);
    } finally {
      setBusy(false);
    }
  };
  return (
    <tr>
      <td>{props.p.email}</td>
      <td class="qd-mono">
        <Show when={editing()} fallback={props.p.advisor ?? "—"}>
          <input
            class="qd-input"
            list="qd-advisor-codes"
            value={code()}
            onInput={(e) => setCode(e.currentTarget.value)}
          />
        </Show>
      </td>
      <td>{t(`quality:advisorPeople.sources.${props.p.source}`)}</td>
      <td class="qd-mono">{props.p.delegated.join(", ") || "—"}</td>
      <td class="qd-campaign-row-actions">
        <Show
          when={editing()}
          fallback={
            <>
              <button type="button" class="fk-btn" onClick={() => setEditing(true)}>
                {t("quality:advisorPeople.link")}
              </button>
              <Show when={props.p.source === "admin"}>
                <button
                  type="button"
                  class="fk-btn"
                  disabled={busy()}
                  onClick={() =>
                    void run(() => advisorsApi.unlink(props.p.account), "quality:advisorPeople.unlinked")
                  }
                >
                  {t("quality:advisorPeople.unlink")}
                </button>
              </Show>
            </>
          }
        >
          <button
            type="button"
            class="fk-btn fk-btn--primary"
            disabled={busy()}
            onClick={() =>
              void run(
                () => advisorsApi.link(props.p.account, code().trim() || null),
                "quality:advisorPeople.linked",
              )
            }
          >
            {t("quality:common.save")}
          </button>
          <button type="button" class="fk-btn" onClick={() => setEditing(false)}>
            {t("quality:common.cancel")}
          </button>
        </Show>
      </td>
    </tr>
  );
};

/**
 * The advisors' people and delegations, for administrators (decision
 * 0098, rulings 1 and 4, and the ruling of 2026-12-07): each person's
 * advisor link, set by hand when the directory's e-mail does not say (an
 * e-mail shared by several codes), and an advisor's code delegated to
 * another person until a day, who then reads that code's rows and gets a
 * copy of its campaign e-mails. The API checks who may and audits it.
 */
export const AdvisorPeople: Component = () => {
  const [page, { refetch }] = createResource(advisorsApi.people);
  const [list, { refetch: relist }] = createResource(advisorsApi.delegations);
  const [query, setQuery] = createSignal("");
  const empty: DelegationForm = { advisor: "", delegate: "", until: "", reason: "" };
  const [form, setForm] = createSignal<DelegationForm>(empty);
  const [busy, setBusy] = createSignal(false);
  const people = () => page()?.people ?? [];
  const codes = createMemo(() => new Set((page()?.advisors ?? []).map((a) => a.code)));
  const emailOf = (account: string) =>
    people().find((p) => p.account === account)?.email ?? account;
  const wrong = () => problem(form(), today(), people(), codes());
  const set = (key: keyof DelegationForm, value: string) => setForm({ ...form(), [key]: value });
  const changed = () => {
    void refetch();
    void relist();
  };
  const delegate = async () => {
    const f = form();
    setBusy(true);
    try {
      await advisorsApi.delegate({
        advisor: f.advisor.trim(),
        delegate: f.delegate,
        until: f.until,
        reason: f.reason.trim(),
      });
      notify(t("quality:advisorPeople.delegated"));
      setForm(empty);
      changed();
    } catch (err) {
      refused(err);
    } finally {
      setBusy(false);
    }
  };
  const revoke = async (d: Delegation) => {
    setBusy(true);
    try {
      await advisorsApi.revoke(d.id);
      notify(t("quality:advisorPeople.revoked"));
      changed();
    } catch (err) {
      refused(err);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div class="qd-advisor-people">
      <LoadFailed when={page.error || list.error} />
      <datalist id="qd-advisor-codes">
        <For each={page()?.advisors ?? []}>
          {(a) => <option value={a.code}>{a.office ?? ""}</option>}
        </For>
      </datalist>

      <h3>{t("quality:advisorPeople.peopleTitle")}</h3>
      <p class="qd-hint">{t("quality:advisorPeople.peopleHint")}</p>
      <label class="qd-field">
        <span>{t("quality:advisorPeople.search")}</span>
        <input class="qd-input" value={query()} onInput={(e) => setQuery(e.currentTarget.value)} />
      </label>
      <div class="qd-table-wrap">
        <table class="table qd-table">
          <thead>
            <tr>
              <th>{t("quality:advisorPeople.person")}</th>
              <th>{t("quality:advisorPeople.code")}</th>
              <th>{t("quality:advisorPeople.source")}</th>
              <th>{t("quality:advisorPeople.delegatedCodes")}</th>
              <th />
            </tr>
          </thead>
          <tbody>
            <For each={found(people(), query())}>
              {(p) => <PersonRow p={p} onChanged={changed} />}
            </For>
          </tbody>
        </table>
      </div>

      <h3>{t("quality:advisorPeople.delegationsTitle")}</h3>
      <p class="qd-hint">{t("quality:advisorPeople.delegationsHint")}</p>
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
            <For each={people()}>{(p) => <option value={p.account}>{p.email}</option>}</For>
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
          <button type="submit" class="fk-btn fk-btn--primary" disabled={busy() || !!wrong()}>
            {t("quality:advisorPeople.delegateAction")}
          </button>
        </div>
      </form>
      <Show
        when={list()?.delegations.length}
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
              <For each={list()?.delegations ?? []}>
                {(d) => (
                  <tr>
                    <td class="qd-mono">{d.advisor}</td>
                    <td>{emailOf(d.delegate)}</td>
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
                          disabled={busy()}
                          onClick={() => void revoke(d)}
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
    </div>
  );
};
