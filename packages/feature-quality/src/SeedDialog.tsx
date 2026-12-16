import { createResource, For, Show, type Component } from "solid-js";
import { formatDateTime, formatNumber } from "@knime-orchestador/i18n";
import { Modal } from "@knime-orchestador/feature-kit/ui";
import { seedApi, type SeedEvent, type SeedStep } from "./seedApi";
import { t } from "./i18n";
import { LoadFailed } from "./Notify";
import { appliedCount, recordedBy, shortHash, stateKey, totalRows } from "./seedHistory";

/**
 * A source's seed (decision 0110): the steps its configuration
 * repository's command sowed into the source's server, each one's state,
 * release, rows, who and when, and every event. Read only: sowing and
 * undoing are the command's, which holds the server's credentials.
 */
export const SeedDialog: Component<{ source: string; onClose: () => void }> = (props) => {
  const [seed] = createResource(
    () => props.source,
    (name) => seedApi.history(name),
  );
  return (
    <Modal open title={t("quality:seed.title", { name: props.source })} onClose={props.onClose}>
      <div class="qd-form">
        <p class="qd-hint">{t("quality:seed.hint")}</p>
        <LoadFailed when={seed.error} />
        <Show when={seed()}>
          {(s) => (
            <Show
              when={s().steps.length > 0}
              fallback={<p class="qd-hint">{t("quality:seed.none")}</p>}
            >
              <p>
                {t("quality:seed.summary", {
                  applied: appliedCount(s().steps),
                  count: s().steps.length,
                })}
              </p>
              <StepsTable steps={s().steps} />
              <details>
                <summary>{t("quality:seed.events")}</summary>
                <EventsTable events={s().events} />
              </details>
            </Show>
          )}
        </Show>
      </div>
    </Modal>
  );
};

const StepsTable: Component<{ steps: SeedStep[] }> = (props) => (
  <table class="table qd-table">
    <thead>
      <tr>
        <th>{t("quality:seed.col.step")}</th>
        <th>{t("quality:seed.col.state")}</th>
        <th>{t("quality:seed.col.rows")}</th>
        <th>{t("quality:seed.col.release")}</th>
        <th>{t("quality:seed.col.when")}</th>
      </tr>
    </thead>
    <tbody>
      <For each={props.steps}>
        {(s) => (
          <tr>
            <td class="qd-mono" title={shortHash(s.hash)}>
              {s.step}
            </td>
            <td>{t(stateKey(s.state))}</td>
            <td title={Object.keys(s.rows).join("\n")}>{formatNumber(totalRows(s.rows))}</td>
            <td class="qd-mono">{s.release}</td>
            <td title={s.recorded_by}>{formatDateTime(s.recorded_at)}</td>
          </tr>
        )}
      </For>
    </tbody>
  </table>
);

const EventsTable: Component<{ events: SeedEvent[] }> = (props) => (
  <table class="table qd-table">
    <thead>
      <tr>
        <th>{t("quality:seed.col.when")}</th>
        <th>{t("quality:seed.col.step")}</th>
        <th>{t("quality:seed.col.event")}</th>
        <th>{t("quality:seed.col.rows")}</th>
        <th>{t("quality:seed.col.hash")}</th>
        <th>{t("quality:seed.col.by")}</th>
      </tr>
    </thead>
    <tbody>
      <For each={props.events}>
        {(e) => (
          <tr>
            <td>{formatDateTime(e.recorded_at)}</td>
            <td class="qd-mono">{e.step}</td>
            <td>{t(stateKey(e.event))}</td>
            <td>{formatNumber(totalRows(e.rows))}</td>
            <td class="qd-mono">{shortHash(e.hash)}</td>
            <td title={e.recorded_by}>{byText(e.recorded_by)}</td>
          </tr>
        )}
      </For>
    </tbody>
  </table>
);

/** Who recorded an event: the agent on its machine, or an account. */
function byText(by: string): string {
  const who = recordedBy(by);
  return "key" in who ? t(who.key, { machine: who.machine }) : who.name;
}
