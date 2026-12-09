import "./quality.css";
import { createResource, createSignal, For, Show, type Component } from "solid-js";
import { ConfirmDialog, Modal, Status } from "@knime-orchestador/feature-kit/ui";
import { may, me } from "./api";
import { refused } from "./CampaignForm";
import { AdvisorPeople } from "./AdvisorPeople";
import { CampaignEditor, goalText, stateTone } from "./CampaignEditor";
import { nameOf, type CampaignOut, type CampaignTab } from "./campaigns";
import { campaignsApi } from "./campaignsApi";
import { t } from "./i18n";
import { LoadFailed, notify } from "./Notify";
import { Tabs } from "./Tabs";

/** What the dialog shows: the list, a new draft, or one campaign. */
export type CampaignPane =
  | { kind: "list" }
  | { kind: "new" }
  | { kind: "open"; id: string; tab?: CampaignTab }
  | { kind: "advisors" };

/**
 * The campaigns, each with its state, dates and goal, the newest first:
 * _Abrir_ opens one; _Eliminar_, after asking, deletes a draft (whoever
 * edits rules) or a withdrawn campaign with all it kept (whoever approves:
 * test campaigns); an approved one is withdrawn first.
 */
export const CampaignList: Component<{
  campaigns: CampaignOut[];
  editor: boolean;
  /** Whoever approves also deletes a withdrawn (test) campaign. */
  approver: boolean;
  onOpen: (id: string) => void;
  onDeleted: (id: string) => void;
}> = (props) => {
  const [deleting, setDeleting] = createSignal<CampaignOut>();
  const [busy, setBusy] = createSignal(false);
  const remove = async () => {
    const c = deleting();
    if (!c) return;
    setBusy(true);
    try {
      await campaignsApi.remove(c.id);
      notify(t("quality:campaigns.deleted"));
      props.onDeleted(c.id);
    } catch (err) {
      refused(err);
    } finally {
      setBusy(false);
      setDeleting(undefined);
    }
  };
  return (
    <Show
      when={props.campaigns.length}
      fallback={<p class="qd-hint">{t("quality:campaigns.none")}</p>}
    >
      <div class="qd-table-wrap">
        <table class="table qd-table">
          <thead>
            <tr>
              <th>{t("quality:campaigns.name")}</th>
              <th>{t("quality:campaigns.state")}</th>
              <th>{t("quality:campaigns.dates")}</th>
              <th>{t("quality:campaigns.goal")}</th>
              <th>{t("quality:campaigns.datasets")}</th>
              <th />
            </tr>
          </thead>
          <tbody>
            <For each={props.campaigns}>
              {(c) => (
                <tr>
                  <td>
                    <button type="button" class="qd-link" onClick={() => props.onOpen(c.id)}>
                      {nameOf(c)}
                    </button>
                  </td>
                  <td>
                    <Status
                      tone={stateTone(c.state)}
                      label={t(`quality:campaigns.states.${c.state}`)}
                    />
                  </td>
                  <td>{`${c.starts_on} → ${c.ends_on}`}</td>
                  <td>{goalText(c.goal)}</td>
                  <td class="qd-mono">{c.datasets.join(", ")}</td>
                  <td class="qd-campaign-row-actions">
                    <button
                      type="button"
                      class="fk-btn fk-btn--sm"
                      onClick={() => props.onOpen(c.id)}
                    >
                      {t("quality:campaigns.open")}
                    </button>
                    <Show
                      when={
                        (props.editor && c.state === "draft") ||
                        (props.approver && c.state === "withdrawn")
                      }
                    >
                      <button
                        type="button"
                        class="fk-btn fk-btn--sm"
                        disabled={busy()}
                        onClick={() => setDeleting(c)}
                      >
                        {t("quality:common.delete")}
                      </button>
                    </Show>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </div>
      <ConfirmDialog
        open={!!deleting()}
        title={t("quality:campaigns.deleteTitle")}
        message={t(
          deleting()?.state === "withdrawn"
            ? "quality:campaigns.deleteWithdrawnText"
            : "quality:campaigns.deleteText",
          { name: deleting() ? nameOf(deleting()!) : "" },
        )}
        confirmLabel={t("quality:common.delete")}
        pending={busy()}
        onCancel={() => setDeleting(undefined)}
        onConfirm={() => void remove()}
      />
    </Show>
  );
};

/**
 * The campaigns (decision 0098, point 8) in one dialog, their CRUD by tabs:
 * _Campañas_ lists them (open, delete a draft), _Nueva campaña_ makes a
 * draft (for whoever edits rules), and an opened campaign has a tab of its
 * own with its summary, scope, schedule and notifications. The API checks
 * again and audits it.
 */
export const CampaignsDialog: Component<{
  initial?: CampaignPane;
  onClose: () => void;
  /** Something was saved, approved or deleted. */
  onChanged?: () => void;
}> = (props) => {
  const first = props.initial ?? { kind: "list" };
  const [current, setCurrent] = createSignal<CampaignPane["kind"]>(first.kind);
  // The campaign opened keeps its tab while the list or a new draft shows.
  const [opened, setOpened] = createSignal(first.kind === "open" ? first : undefined);
  const [all, { refetch }] = createResource(campaignsApi.list);
  const [who] = createResource(me);
  const editor = () => may(who(), "quality:EditRules");
  const approver = () => may(who(), "quality:ApproveRules");
  const linker = () => may(who(), "quality:LinkAdvisors") || may(who(), "admin:ManageUsers");
  const changed = () => {
    void refetch();
    props.onChanged?.();
  };
  const open = (id: string, tab?: CampaignTab) => {
    setOpened({ kind: "open", id, tab });
    setCurrent("open");
  };
  const openName = () =>
    (() => {
      const c = all()?.campaigns.find((x) => x.id === opened()?.id);
      return c ? nameOf(c) : t("quality:campaigns.campaign");
    })();
  const tabs = () => [
    { id: "list", label: t("quality:campaigns.title") },
    ...(editor() ? [{ id: "new", label: t("quality:campaigns.new") }] : []),
    ...(opened() ? [{ id: "open", label: openName() }] : []),
    ...(linker() ? [{ id: "advisors", label: t("quality:advisorPeople.title") }] : []),
  ];
  const toList = () => setCurrent("list");
  const forget = (id?: string) => {
    if (!id || id === opened()?.id) setOpened(undefined);
  };
  return (
    <Modal open title={t("quality:campaigns.title")} onClose={props.onClose}>
      <div class="qd-campaigns-dialog">
        <Tabs
          tabs={tabs()}
          current={current()}
          onChoose={(id) => setCurrent(id as CampaignPane["kind"])}
        />
        <LoadFailed when={all.error} />
        <Show when={current() === "list"}>
          <p class="qd-hint">{t("quality:campaigns.subtitle")}</p>
          <Show when={all()}>
            {(out) => (
              <CampaignList
                campaigns={out().campaigns}
                editor={editor()}
                approver={approver()}
                onOpen={(id) => open(id)}
                onDeleted={(id) => {
                  forget(id);
                  changed();
                }}
              />
            )}
          </Show>
        </Show>
        <Show when={current() === "new"}>
          <CampaignEditor
            editor={editor()}
            approver={approver()}
            onClose={toList}
            onChanged={(saved) => {
              changed();
              if (saved) open(saved);
            }}
          />
        </Show>
        <Show when={current() === "advisors" && linker()}>
          <AdvisorPeople />
        </Show>
        <Show when={current() === "open" && opened()} keyed>
          {(o) => (
            <CampaignEditor
              id={o.id}
              tab={o.tab}
              editor={editor()}
              approver={approver()}
              onClose={toList}
              onChanged={(saved) => {
                changed();
                if (!saved) {
                  forget();
                  toList();
                }
              }}
            />
          )}
        </Show>
      </div>
    </Modal>
  );
};
