import { createMemo, createResource, createSignal, For, Show, type Component } from "solid-js";
import { QualityError } from "./apiCore";
import { DelegationFormView, DelegationsTable, type Act } from "./AdvisorDelegations";
import { found } from "./advisorPeople";
import { advisorsApi, type AdvisorPerson } from "./advisorsApi";
import { refusalOf } from "./campaigns";
import { t } from "./i18n";
import { LoadFailed, notify, warn } from "./Notify";

function refused(err: unknown) {
  const code = err instanceof QualityError ? refusalOf(err.body) : undefined;
  if (code) warn(t(`quality:advisorPeople.refusal.${code}`));
  else notify(t("quality:common.loadError"), true);
}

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
                    void run(
                      () => advisorsApi.unlink(props.p.account),
                      "quality:advisorPeople.unlinked",
                    )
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

/** Every person who may be linked to an advisor, found by e-mail or code. */
const PeopleTable: Component<{ people: AdvisorPerson[]; onChanged: () => void }> = (props) => {
  const [query, setQuery] = createSignal("");
  return (
    <>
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
            <For each={found(props.people, query())}>
              {(p) => <PersonRow p={p} onChanged={props.onChanged} />}
            </For>
          </tbody>
        </table>
      </div>
    </>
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
  const [busy, setBusy] = createSignal(false);
  const people = () => page()?.people ?? [];
  const codes = createMemo(() => new Set((page()?.advisors ?? []).map((a) => a.code)));
  const emailOf = (account: string) =>
    people().find((p) => p.account === account)?.email ?? account;
  const changed = () => {
    void refetch();
    void relist();
  };
  const act: Act = async (call, done) => {
    setBusy(true);
    try {
      await call();
      notify(t(done));
      changed();
      return true;
    } catch (err) {
      refused(err);
      return false;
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

      <PeopleTable people={people()} onChanged={changed} />

      <h3>{t("quality:advisorPeople.delegationsTitle")}</h3>
      <p class="qd-hint">{t("quality:advisorPeople.delegationsHint")}</p>
      <DelegationFormView people={people()} codes={codes()} busy={busy()} act={act} />
      <DelegationsTable
        delegations={list()?.delegations ?? []}
        emailOf={emailOf}
        busy={busy()}
        act={act}
      />
    </div>
  );
};
