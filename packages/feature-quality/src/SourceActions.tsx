import { createResource, createSignal, lazy, Show, type Component } from "solid-js";
import { A } from "@solidjs/router";
import { sourcesApi, type DeclaredSource, type SourceView } from "./api";
import { openFiles } from "./FilesDialog";
import { t } from "./i18n";
import { SourceDelete } from "./SourceDelete";
import { SourceForm } from "./SourceForm";
import { openMenu, type MenuItem } from "./TreeMenu";

// The seed's dialog (decision 0110), loaded the first time it opens.
const SeedDialog = lazy(() => import("./SeedDialog").then((m) => ({ default: m.SeedDialog })));

// A source's quality dashboard (decision 0116), loaded the first time it opens.
const SourceDashboardDialog = lazy(() =>
  import("./SourceDashboardDialog").then((m) => ({ default: m.SourceDashboardDialog })),
);

// The campaigns' dialog, loaded the first time it opens.
const CampaignsDialog = lazy(() =>
  import("./CampaignsDialog").then((m) => ({ default: m.CampaignsDialog })),
);

/** The drivers a source's form offers, asked once. */
let known: ReturnType<typeof sourcesApi.drivers> | undefined;
const loadDrivers = () => {
  if (!known) {
    known = sourcesApi.drivers();
    known.catch(() => (known = undefined));
  }
  return known;
};

/**
 * The tree's header (decision 0043): its sources, and _+_ for whoever may
 * make something from here: a database to link (a new source, who manages
 * sources) and, for whoever reads rules, the campaigns' dialog (decision
 * 0098: their list, a new draft, each campaign), opened here. Whoever only
 * reads campaigns gets the dialog under its name, not under _+_ (they add
 * nothing).
 */
export const NewSource: Component<{
  manages: boolean;
  /** May read the campaigns. */
  campaigns: boolean;
  /** May write a campaign's draft (quality:EditRules). */
  editsCampaigns?: boolean;
  onSaved: (name: string) => void;
}> = (props) => {
  const [open, setOpen] = createSignal(false);
  // Asked only of whoever may link a source.
  const [drivers] = createResource(() => props.manages || undefined, loadDrivers);
  const [campaigns, setCampaigns] = createSignal(false);
  const items = (): MenuItem[] => [
    ...(props.manages && drivers()
      ? [{ label: t("quality:sources.link"), run: () => setOpen(true) }]
      : []),
    ...(props.campaigns
      ? [{ label: t("quality:campaigns.title"), run: () => setCampaigns(true) }]
      : []),
  ];
  const adds = () => props.manages || (props.campaigns && !!props.editsCampaigns);
  return (
    <div class="qd-explorer__head">
      <A class="qd-explorer__title" href="/quality/sources" title={t("quality:sources.allHint")}>
        {t("quality:sources.title")}
      </A>
      <Show when={!adds() && props.campaigns}>
        <button type="button" class="qd-explorer__link" onClick={() => setCampaigns(true)}>
          {t("quality:campaigns.title")}
        </button>
      </Show>
      <Show when={adds() && items().length > 0}>
        <button
          type="button"
          class="qd-explorer__add"
          title={t("quality:explorer.add")}
          aria-label={t("quality:explorer.add")}
          aria-haspopup="menu"
          onClick={(e) => openMenu(e, items())}
        >
          +
        </button>
      </Show>
      <Show when={open() && drivers()}>
        <SourceForm
          drivers={drivers() ?? []}
          onClose={() => setOpen(false)}
          onSaved={(_text, name) => {
            setOpen(false);
            props.onSaved(name);
          }}
        />
      </Show>
      <Show when={campaigns()}>
        <CampaignsDialog onClose={() => setCampaigns(false)} />
      </Show>
    </div>
  );
};

/** The source asked to be edited or deleted from its menu, and what to do once changed. */
const [editing, setEditing] = createSignal<{ source: SourceView; onChanged: () => void }>();
const [deleting, setDeleting] = createSignal<{ source: SourceView; onChanged: () => void }>();
/** The source whose seed is shown (decision 0110). */
const [seeding, setSeeding] = createSignal<string>();
/** The source whose quality dashboard's check is shown (decision 0116). */
const [dashboard, setDashboard] = createSignal<string>();

/**
 * A source's menu in the tree (decision 0043): its seed for whoever sees it
 * (decision 0110), and, for whoever manages sources, list its tables
 * again, _Edit_ its form and _Delete_ it (refused while a dataset reads it).
 */
export function sourceMenu(
  source: SourceView,
  manages: boolean,
  listAgain: () => void,
  onChanged: () => void,
  lands = false,
  openPage?: () => void,
  openLoads?: () => void,
): MenuItem[] {
  const seed = { label: t("quality:seed.menu"), run: () => setSeeding(source.name) };
  // Its quality dashboard in BI (decision 0116), every source's.
  const board = {
    label: t("quality:sourceDashboard.menu"),
    run: () => setDashboard(source.name),
  };
  // Its loads watched (decision 0115), every source's.
  const loads = openLoads ? [{ label: t("quality:loads.menu"), run: openLoads }] : [];
  // A files source (decision 0114): its page, from its files to its first
  // cut (amendment of 2026-12-24); the old dialog where no page opens.
  const files =
    source.driver === "files"
      ? [
          {
            label: t("quality:flow.menu"),
            run: openPage ?? (() => openFiles(source.name, lands, manages)),
          },
        ]
      : [];
  if (!manages) return [...files, ...loads, board, seed];
  return [
    ...files,
    ...loads,
    board,
    { label: t("quality:explorer.listAgain"), run: listAgain },
    { label: t("quality:common.edit"), run: () => setEditing({ source, onChanged }) },
    { label: t("quality:common.delete"), run: () => setDeleting({ source, onChanged }) },
    seed,
  ];
}

/** The declared source whose credentials are being written, and what to do once saved. */
const [completing, setCompleting] = createSignal<{
  source: DeclaredSource;
  onChanged: () => void;
}>();

/**
 * A declared source's menu (sdk decision 0025): the configuration names it
 * without secrets; whoever manages sources writes its credentials, in its
 * form filled in from the declaration, and that saves it.
 */
export function declaredMenu(source: DeclaredSource, onChanged: () => void): MenuItem[] {
  return [
    { label: t("quality:sources.complete"), run: () => setCompleting({ source, onChanged }) },
  ];
}

/** The source's form and its deletion, opened from its menu; once in the explorer. */
export const SourceActionsHost: Component = () => {
  // Asked when a source's form opens (whoever may change sources).
  const [drivers] = createResource(
    () => (editing() || completing() ? true : undefined),
    loadDrivers,
  );
  return (
    <>
      <Show when={editing() && drivers()}>
        <SourceForm
          drivers={drivers() ?? []}
          editing={editing()!.source}
          onClose={() => setEditing(undefined)}
          onSaved={() => {
            const e = editing();
            setEditing(undefined);
            e?.onChanged();
          }}
        />
      </Show>
      <Show when={completing() && drivers()}>
        <SourceForm
          drivers={drivers() ?? []}
          declared={completing()!.source}
          onClose={() => setCompleting(undefined)}
          onSaved={() => {
            const c = completing();
            setCompleting(undefined);
            c?.onChanged();
          }}
        />
      </Show>
      <Show when={deleting()} keyed>
        {(d) => (
          <SourceDelete
            source={d.source}
            onClose={() => setDeleting(undefined)}
            onDone={d.onChanged}
          />
        )}
      </Show>
      <Show when={seeding()}>
        {(name) => <SeedDialog source={name()} onClose={() => setSeeding(undefined)} />}
      </Show>
      <Show when={dashboard()}>
        {(name) => (
          <SourceDashboardDialog source={name()} onClose={() => setDashboard(undefined)} />
        )}
      </Show>
    </>
  );
};
