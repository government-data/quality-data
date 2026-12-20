import { createMemo, createResource, createSignal, For, Show, type Component } from "solid-js";
import { QualityError } from "./apiCore";
import { DelegationFormView, DelegationsTable, type Act } from "./OwnerDelegations";
import { found } from "./ownerPeople";
import { ownersApi, type OwnerPerson } from "./ownersApi";
import { refusalOf } from "./campaigns";
import { t } from "./i18n";
import { LoadFailed, notify, warn } from "./Notify";

function refused(err: unknown) {
  const code = err instanceof QualityError ? refusalOf(err.body) : undefined;
  if (code) warn(t(`quality:ownerPeople.refusal.${code}`));
  else notify(t("quality:common.loadError"), true);
}

/**
 * One person's link: the code shown with where it comes from; _Vincular_
 * sets a code by hand (it wins over the e-mail match), _Volver al
 * correo_ removes that and links by e-mail again.
 */
const PersonRow: Component<{ p: OwnerPerson; onChanged: () => void }> = (props) => {
  const [editing, setEditing] = createSignal(false);
  const [code, setCode] = createSignal(props.p.owner ?? "");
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
        <Show when={editing()} fallback={props.p.owner ?? "—"}>
          <input
            class="qd-input"
            list="qd-owner-codes"
            value={code()}
            onInput={(e) => setCode(e.currentTarget.value)}
          />
        </Show>
      </td>
      <td>{t(`quality:ownerPeople.sources.${props.p.source}`)}</td>
      <td class="qd-mono">{props.p.delegated.join(", ") || "—"}</td>
      <td class="qd-campaign-row-actions">
        <Show
          when={editing()}
          fallback={
            <>
              <button type="button" class="fk-btn" onClick={() => setEditing(true)}>
                {t("quality:ownerPeople.link")}
              </button>
              <Show when={props.p.source === "admin"}>
                <button
                  type="button"
                  class="fk-btn"
                  disabled={busy()}
                  onClick={() =>
                    void run(
                      () => ownersApi.unlink(props.p.account),
                      "quality:ownerPeople.unlinked",
                    )
                  }
                >
                  {t("quality:ownerPeople.unlink")}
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
                () => ownersApi.link(props.p.account, code().trim() || null),
                "quality:ownerPeople.linked",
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

/** Every person who may be linked to an owner, found by e-mail or code. */
const PeopleTable: Component<{ people: OwnerPerson[]; onChanged: () => void }> = (props) => {
  const [query, setQuery] = createSignal("");
  return (
    <>
      <h3>{t("quality:ownerPeople.peopleTitle")}</h3>
      <p class="qd-hint">{t("quality:ownerPeople.peopleHint")}</p>
      <label class="qd-field">
        <span>{t("quality:ownerPeople.search")}</span>
        <input class="qd-input" value={query()} onInput={(e) => setQuery(e.currentTarget.value)} />
      </label>
      <div class="qd-table-wrap">
        <table class="table qd-table">
          <thead>
            <tr>
              <th>{t("quality:ownerPeople.person")}</th>
              <th>{t("quality:ownerPeople.code")}</th>
              <th>{t("quality:ownerPeople.source")}</th>
              <th>{t("quality:ownerPeople.delegatedCodes")}</th>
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
 * The owners' people and delegations, for administrators (decision
 * 0098, rulings 1 and 4, and the ruling of 2026-12-07): each person's
 * owner link, set by hand when the directory's e-mail does not say (an
 * e-mail shared by several codes), and an owner's code delegated to
 * another person until a day, who then reads that code's rows and gets a
 * copy of its campaign e-mails. The API checks who may and audits it.
 */
export const OwnerPeople: Component = () => {
  const [page, { refetch }] = createResource(ownersApi.people);
  const [list, { refetch: relist }] = createResource(ownersApi.delegations);
  const [busy, setBusy] = createSignal(false);
  const people = () => page()?.people ?? [];
  const codes = createMemo(() => new Set((page()?.owners ?? []).map((a) => a.code)));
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
    <div class="qd-owner-people">
      <LoadFailed when={page.error || list.error} />
      <datalist id="qd-owner-codes">
        <For each={page()?.owners ?? []}>
          {(a) => <option value={a.code}>{a.group ?? ""}</option>}
        </For>
      </datalist>

      <PeopleTable people={people()} onChanged={changed} />

      <h3>{t("quality:ownerPeople.delegationsTitle")}</h3>
      <p class="qd-hint">{t("quality:ownerPeople.delegationsHint")}</p>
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
