import { formatNumber } from "@knime-orchestador/i18n";
import "./quality.css";
import { createEffect, createResource, createSignal, For, Show, type Component } from "solid-js";
import { buildDraftKey, useDraft } from "@knime-orchestador/feature-kit";
import { ConfirmDialog, DraftOffer, Status } from "@knime-orchestador/feature-kit/ui";
import { rulesApi } from "./api";
import { refused, Scope, When, type Set } from "./CampaignForm";
import {
  nameOf,
  bodyOf,
  emptyForm,
  formOf,
  type ApprovalOut,
  type Campaign,
  type CampaignOut,
  type CampaignForm as Form,
  type CampaignTab,
  type CampaignView,
} from "./campaigns";
import { campaignsApi } from "./campaignsApi";
import { CampaignWithdraw } from "./CampaignWithdraw";
import { counted, t } from "./i18n";
import { LoadFailed, notify, warn } from "./Notify";
import { Tabs } from "./Tabs";

/** "Close 80 % of the findings open at the start", "A score of at least 95". */
export const goalText = (goal: Campaign["goal"]) =>
  t(`quality:campaigns.goalText.${goal.kind}`, { target: goal.target });

/** How often it writes, and its options. */
const scheduleText = (s: Campaign["schedule"]) => {
  const parts = [
    s.every === "weekly"
      ? t("quality:campaigns.weeklyText", {
          count: s.weeks ?? 1,
          weekday: t(`quality:campaigns.weekdays.${s.weekday ?? 1}`),
        })
      : t(`quality:campaigns.everys.${s.every}`),
    `${s.time} (${s.timezone ?? ""})`,
  ];
  if (s.after_cut) parts.push(t("quality:campaigns.afterCut"));
  if (s.reminder_days != null) {
    parts.push(t("quality:campaigns.reminderText", { count: s.reminder_days }));
  }
  return parts.join(" · ");
};

const scopeText = (c: Campaign) => {
  const dims = c.rules.dimensions ?? [];
  const rules = dims.length
    ? dims.map((d) => t(`quality:campaigns.dimension.${d}`)).join(", ")
    : t("quality:campaigns.allDimensions");
  const a = c.owners;
  const owners =
    a.kind === "all"
      ? t("quality:campaigns.ownerKinds.all")
      : a.kind === "group"
        ? `${t("quality:campaigns.group")}: ${a.group}`
        : t("quality:campaigns.listCount", { count: a.codes.length });
  return [`${t("quality:campaigns.rulesFollowed")}: ${rules}`, owners];
};

/** A state's chip tone: approved runs, withdrawn stopped, a draft waits. */
export const stateTone = (state: string) =>
  state === "approved" ? "good" : state === "withdrawn" ? "warning" : "neutral";

/** Its state, dates, goal, schedule and scope, in a few lines. */
const Summary: Component<{ c: CampaignOut }> = (props) => (
  <div class="qd-campaign-summary">
    <Status
      tone={stateTone(props.c.state)}
      label={t(`quality:campaigns.states.${props.c.state}`)}
    />
    <p>{`${props.c.starts_on} → ${props.c.ends_on} · ${goalText(props.c.goal)}`}</p>
    <p>{scheduleText(props.c.schedule)}</p>
    <p class="qd-mono">{props.c.datasets.join(", ")}</p>
    <For each={scopeText(props.c)}>{(line) => <p class="qd-hint">{line}</p>}</For>
    <Show when={props.c.approved_by}>
      <p class="qd-hint">{t("quality:campaigns.approvedBy", { at: props.c.approved_at ?? "" })}</p>
    </Show>
    <Show when={props.c.withdrawn_at}>
      <p class="qd-hint">
        {t("quality:campaigns.withdrawnBy", {
          at: props.c.withdrawn_at ?? "",
          reason: props.c.withdrawn_reason ?? "",
        })}
      </p>
    </Show>
  </div>
);

/** The notifications' counts and the owners not notified, with why. */
const Deliveries: Component<{ v: CampaignView }> = (props) => (
  <div class="qd-campaign-summary">
    <p>
      <For each={["sent", "queued", "bounced", "failed", "not_notified"] as const}>
        {(k) => (
          <span class="qd-campaign-count">
            {t(`quality:campaigns.count.${k}`)}: <strong>{props.v.deliveries[k]}</strong>
          </span>
        )}
      </For>
    </p>
    <p class="qd-hint">
      {t("quality:campaigns.summary", {
        sends: counted("sends", props.v.sends),
        inScope: counted("ownersInScope", props.v.owners),
        invited: counted("invited", props.v.invited),
      })}
    </p>
    <Show when={props.v.not_notified.length}>
      <h3>{t("quality:campaigns.notNotified")}</h3>
      <ul class="qd-campaign-list">
        <For each={props.v.not_notified}>
          {(n) => (
            <li>
              <span class="qd-mono">{n.owner}</span> — {t(`quality:campaigns.reasons.${n.reason}`)}
            </li>
          )}
        </For>
      </ul>
    </Show>
  </div>
);

/** What approving does, said before it is done. */
const approvalText = (a: ApprovalOut) =>
  t("quality:campaigns.approvalText", {
    rules: counted("rules", a.rules),
    reachable: counted("ownersOf", a.owners, {
      n: formatNumber(a.reachable),
      total: formatNumber(a.owners),
    }),
    invite: counted("newAccounts", a.to_invite),
    missing: counted("notNotified", a.not_notified.length),
  });

/** The draft's fields of the scope or the schedule tab; read only unless editable. */
const Fields: Component<{
  tab: CampaignTab;
  f: Form;
  set: Set;
  datasets: string[];
  disabled: boolean;
  approved: boolean;
}> = (props) => (
  <>
    <Show when={props.approved}>
      <p class="qd-hint">{t("quality:campaigns.readOnly")}</p>
    </Show>
    <fieldset class="qd-campaign-fields" disabled={props.disabled}>
      <Show when={props.tab === "scope"} fallback={<When f={props.f} set={props.set} />}>
        <label class="qd-field">
          <span>{t("quality:campaigns.name")}</span>
          <input value={props.f.name} onInput={(e) => props.set("name", e.currentTarget.value)} />
        </label>
        <label class="qd-field">
          <span>{t("quality:campaigns.nameEn")}</span>
          <input
            value={props.f.nameEn}
            placeholder={t("quality:campaigns.nameEnHint")}
            onInput={(e) => props.set("nameEn", e.currentTarget.value)}
          />
        </label>
        <Scope f={props.f} set={props.set} datasets={props.datasets} />
      </Show>
    </fieldset>
  </>
);

/**
 * Delete (a stored draft), close, save the draft, approve (a stored draft),
 * withdraw (an approved one, for whoever approves).
 */
const Actions: Component<{
  stored: boolean;
  editable: boolean;
  withdrawable: boolean;
  busy: boolean;
  onDelete: () => void;
  onClose: () => void;
  onApprove: () => void;
  onWithdraw: () => void;
}> = (props) => (
  <footer class="qd-campaign-actions">
    <Show when={props.withdrawable}>
      <button
        type="button"
        class="fk-btn qd-campaign-delete"
        disabled={props.busy}
        onClick={() => props.onWithdraw()}
      >
        {t("quality:campaigns.withdraw")}
      </button>
    </Show>
    <Show when={props.stored && props.editable}>
      <button
        type="button"
        class="fk-btn qd-campaign-delete"
        disabled={props.busy}
        onClick={() => props.onDelete()}
      >
        {t("quality:campaigns.delete")}
      </button>
    </Show>
    <button type="button" class="fk-btn" onClick={() => props.onClose()}>
      {t("quality:campaigns.back")}
    </button>
    <Show when={props.editable}>
      <button
        type="submit"
        class="fk-btn"
        classList={{ "fk-btn--primary": !props.stored }}
        disabled={props.busy}
      >
        {t("quality:campaigns.saveDraft")}
      </button>
    </Show>
    <Show when={props.stored && props.editable}>
      <button
        type="button"
        class="fk-btn fk-btn--primary"
        disabled={props.busy}
        onClick={() => props.onApprove()}
      >
        {t("quality:campaigns.approve")}
      </button>
    </Show>
  </footer>
);

/** Its tabs: a new draft has no summary nor notifications yet. */
const tabsOf = (stored: boolean) => [
  ...(stored ? [{ id: "summary", label: t("quality:campaigns.summaryTab") }] : []),
  { id: "scope", label: t("quality:campaigns.scopeTitle") },
  { id: "when", label: t("quality:campaigns.whenTitle") },
  ...(stored ? [{ id: "deliveries", label: t("quality:campaigns.deliveries") }] : []),
];

/**
 * Approving (what it does, said first), deleting (the draft's name) and
 * withdrawing (with a reason), confirmed.
 */
const Confirms: Component<{
  approval?: ApprovalOut;
  /** Deleting the draft or withdrawing the approved campaign, asked. */
  confirm?: "delete" | "withdraw";
  c?: CampaignOut;
  busy: boolean;
  onCancel: () => void;
  onApprove: () => void;
  onDelete: () => void;
  onWithdrawn: () => void;
}> = (props) => (
  <>
    <Show when={props.confirm === "withdraw" && props.c} keyed>
      {(c) => (
        <CampaignWithdraw
          id={c.id}
          name={nameOf(c)}
          onCancel={() => props.onCancel()}
          onDone={() => props.onWithdrawn()}
        />
      )}
    </Show>
    <ConfirmDialog
      open={!!props.approval}
      title={t("quality:campaigns.approveTitle")}
      message={props.approval ? approvalText(props.approval) : ""}
      confirmLabel={t("quality:campaigns.approve")}
      pending={props.busy}
      onCancel={() => props.onCancel()}
      onConfirm={() => props.onApprove()}
    />
    <ConfirmDialog
      open={props.confirm === "delete"}
      title={t("quality:campaigns.deleteTitle")}
      message={t("quality:campaigns.deleteText", { name: props.c ? nameOf(props.c) : "" })}
      confirmLabel={t("quality:campaigns.delete")}
      pending={props.busy}
      onCancel={() => props.onCancel()}
      onConfirm={() => props.onDelete()}
    />
  </>
);

/** The tab shown: the summary, the notifications, or the draft's fields. */
const Panel: Component<{
  tab: CampaignTab;
  view?: CampaignView;
  draft: boolean;
  f: Form;
  set: Set;
  datasets: string[];
  disabled: boolean;
}> = (props) => (
  <div class="qd-campaign-panel" role="tabpanel">
    <Show when={props.tab === "summary" && props.view}>{(v) => <Summary c={v().campaign} />}</Show>
    <Show when={props.tab === "deliveries" && props.view}>{(v) => <Deliveries v={v()} />}</Show>
    <Show when={props.tab === "scope" || props.tab === "when"}>
      <Fields
        approved={!props.draft}
        tab={props.tab}
        f={props.f}
        set={props.set}
        datasets={props.datasets}
        disabled={props.disabled}
      />
    </Show>
  </div>
);

/** The datasets' names, to choose a campaign's from. */
const datasetNames = async () => (await rulesApi.datasets()).map((d) => d.name).sort();

/** Runs `run` busy, a refusal said as a warning. */
const busyWhile = (setBusy: (b: boolean) => void) => async (run: () => Promise<void>) => {
  setBusy(true);
  try {
    await run();
  } catch (err) {
    refused(err);
  } finally {
    setBusy(false);
  }
};

/**
 * A stored campaign's values into the form once read; what was typed and
 * not saved survives the session's end (`useDraft`), counted from once a
 * stored campaign is read, and only while it may be changed.
 */
function campaignForm(
  id: string | undefined,
  view: () => CampaignView | undefined,
  f: () => Form,
  setF: (f: Form) => void,
) {
  const [loaded, setLoaded] = createSignal(!id);
  createEffect(() => {
    const v = view();
    if (v) setF(formOf(v.campaign));
    if (v?.campaign.state === "draft") setLoaded(true);
  });
  return useDraft(buildDraftKey("/quality/campaigns", "campaign", id ?? "new"), f, {
    ready: loaded,
    restore: (v) => setF({ ...f(), ...v }),
  });
}

/**
 * A campaign in the campaigns' dialog (decision 0098, rulings 5 to 7), by tabs:
 * a new one has its scope and schedule; a stored one also its summary and
 * its notifications. A draft is changed, deleted or approved here (a
 * steward approves after reading how many owners it notifies and
 * accounts it invites); an approved one only reads, and whoever approves
 * may withdraw it, with a reason. The API checks again and audits it.
 */
export const CampaignEditor: Component<{
  /** None: a new draft. */
  id?: string;
  tab?: CampaignTab;
  /** Holds `quality:EditRules`. */
  editor: boolean;
  /** Holds `quality:ApproveRules`: may withdraw an approved campaign. */
  approver: boolean;
  /** Back to the list. */
  onClose: () => void;
  /** Saved (its id), approved, or deleted (no id): the list reads again. */
  onChanged: (saved?: string) => void;
}> = (props) => {
  const [tab, setTab] = createSignal<CampaignTab>(props.tab ?? (props.id ? "summary" : "scope"));
  const [f, setF] = createSignal<Form>(emptyForm());
  const [busy, setBusy] = createSignal(false);
  const [asking, setAsking] = createSignal<ApprovalOut>();
  const [confirm, setConfirm] = createSignal<"delete" | "withdraw">();
  const set: Set = (key, value) => setF((x) => ({ ...x, [key]: value }));
  const [datasets] = createResource(datasetNames);
  const [view, { refetch }] = createResource(() => props.id, campaignsApi.read);
  const kept = campaignForm(props.id, view, f, setF);
  const stored = () => view()?.campaign;
  const draft = () => !props.id || stored()?.state === "draft";
  const editable = () => props.editor && draft();
  const act = busyWhile(setBusy);
  const reread = () => {
    setConfirm(undefined);
    void refetch();
    props.onChanged(props.id);
  };
  const save = () => {
    const out = bodyOf(f());
    if ("problem" in out) return warn(t(`quality:campaigns.problem.${out.problem}`));
    return act(async () => {
      const saved = props.id
        ? await campaignsApi.update(props.id, out.body)
        : await campaignsApi.create(out.body);
      notify(t("quality:campaigns.saved"));
      await kept.done();
      if (props.id) void refetch();
      props.onChanged(saved.id);
    });
  };
  const ask = () => act(async () => void setAsking(await campaignsApi.approval(props.id!)));
  const approve = () =>
    act(async () => {
      await campaignsApi.approve(props.id!);
      setAsking(undefined);
      notify(t("quality:campaigns.approved"));
      reread();
    });
  const remove = () =>
    act(async () => {
      await campaignsApi.remove(props.id!);
      setConfirm(undefined);
      props.onChanged();
    });
  return (
    <div class="qd-campaign-editor">
      <LoadFailed when={datasets.error ?? view.error} />
      <Tabs
        tabs={tabsOf(!!props.id)}
        current={tab()}
        onChoose={(id) => setTab(id as CampaignTab)}
      />
      <DraftOffer draft={kept} />
      <form
        class="qd-campaign-dialog"
        onSubmit={(e) => {
          e.preventDefault();
          if (editable()) void save();
        }}
      >
        <Panel
          tab={tab()}
          view={view()}
          draft={draft()}
          f={f()}
          set={set}
          datasets={datasets() ?? []}
          disabled={!editable() || busy()}
        />
        <Actions
          stored={!!props.id}
          editable={editable()}
          withdrawable={props.approver && stored()?.state === "approved"}
          busy={busy()}
          onDelete={() => setConfirm("delete")}
          onClose={() => void kept.done().then(props.onClose)}
          onApprove={ask}
          onWithdraw={() => setConfirm("withdraw")}
        />
      </form>
      <Confirms
        approval={asking()}
        confirm={confirm()}
        c={stored()}
        busy={busy()}
        onCancel={() => {
          setAsking(undefined);
          setConfirm(undefined);
        }}
        onApprove={approve}
        onDelete={remove}
        onWithdrawn={reread}
      />
    </div>
  );
};
