import { For, Match, Show, Switch, type Component } from "solid-js";
import { Spiral } from "@knime-orchestador/feature-kit/ui";
import type { CheckOut, FindingOut, FormatOut, RuleView } from "./api";
import { CodeTab } from "./RuleCode";
import { isStyle } from "./editor";
import { LintIcon } from "./LintIcon";
import { t } from "./i18n";
import type { Columns } from "./ColumnsPicker";
import { ResultTab, type TestReveal } from "./ResultTab";
import { untestable, type TestState } from "./ruleTest";

/** A finding's quick fix: what it writes, and doing it. */
export interface Fix {
  alert: string;
  apply: () => void;
}

/**
 * A finding, with the line it is on; a click goes there. A rule with no
 * alert (`QR021`) offers the one its check proposes, written into the
 * editor only: saved as anything typed is.
 */
const FindingRow: Component<{
  f: FindingOut;
  onGo: (line: number) => void;
  fix?: (f: FindingOut) => Fix | undefined;
}> = (props) => (
  <li class="qd-finding-row">
    <button
      type="button"
      class="qd-finding"
      disabled={!props.f.line}
      onClick={() => props.f.line && props.onGo(props.f.line)}
    >
      <LintIcon
        severity={props.f.severity === "error" ? "error" : "warning"}
        label={t(props.f.severity === "error" ? "quality:editor.error" : "quality:editor.warning")}
      />
      <span class="qd-finding__message">{props.f.message}</span>
      <span class="qd-mono qd-code">{props.f.code}</span>
      <Show when={props.f.line}>
        {(line) => <span class="qd-code">{t("quality:editor.line", { line: line() })}</span>}
      </Show>
    </button>
    <Show when={props.fix?.(props.f)}>
      {(fix) => (
        <button
          type="button"
          class="qd-link qd-finding-fix"
          title={t("quality:editor.addAlertTitle", { alert: fix().alert })}
          onClick={() => fix().apply()}
        >
          {t("quality:editor.addAlert")}
        </button>
      )}
    </Show>
  </li>
);

const Findings: Component<{
  findings: FindingOut[];
  empty: string;
  onGo: (line: number) => void;
  fix?: (f: FindingOut) => Fix | undefined;
}> = (props) => (
  <Show when={props.findings.length > 0} fallback={<p class="qd-hint">{props.empty}</p>}>
    <ul class="qd-findings">
      <For each={props.findings}>
        {(f) => <FindingRow f={f} onGo={props.onGo} fix={props.fix} />}
      </For>
    </ul>
  </Show>
);

/** Each rule in words (decision 0019, point 9), its SQL per engine folded. */
const RulesRead: Component<{ rules: RuleView[] }> = (props) => (
  <Show
    when={props.rules.length > 0}
    fallback={<p class="qd-hint">{t("quality:editor.noRules")}</p>}
  >
    <For each={props.rules}>
      {(r) => (
        <section class="qd-rule-read">
          <h3>
            <span class="qd-mono">{r.id}</span>{" "}
            <span class="qd-hint">
              {r.kind} · {r.dimension} · {r.severity}
            </span>
          </h3>
          <p>
            <b>{t("quality:rules.applies")}:</b> {r.applies}
          </p>
          <p>
            <b>{t("quality:rules.col.fails")}:</b> {r.fails}
          </p>
          <Show when={r.skips}>
            {(s) => (
              <p>
                <b>{t("quality:editor.skips")}:</b> {s()}
              </p>
            )}
          </Show>
          <details>
            <summary>{t("quality:editor.sql")}</summary>
            <Show when={Object.keys(r.sql).length > 0} fallback={<pre class="qd-yaml">—</pre>}>
              <For each={Object.entries(r.sql)}>
                {([engine, sql]) => (
                  <>
                    <p class="qd-hint">{engine}</p>
                    <pre class="qd-yaml">{sql}</pre>
                  </>
                )}
              </For>
            </Show>
          </details>
        </section>
      )}
    </For>
  </Show>
);

/**
 * _Result_: the last test, or why the file cannot be tested (the global
 * rules, a file with no rule); refused for lint, the errors that keep it
 * from running, a click to their line.
 */
const ResultPane: Component<{
  test: TestState;
  check?: CheckOut;
  code?: { file: string };
  dataset?: string;
  onRule: (rule: string) => void;
  columns?: Columns;
  reveal?: TestReveal;
  onGo: (line: number) => void;
}> = (props) => (
  <>
    <ResultTab
      test={props.test}
      untestable={untestable(props.code?.file ?? "", props.check?.rules.length)}
      dataset={props.dataset}
      onRule={props.onRule}
      columns={props.columns}
      reveal={props.reveal}
    />
    <Show when={props.test.phase === "refused" && props.test.findings}>
      {(found) => <Findings findings={found()} empty="" onGo={props.onGo} />}
    </Show>
  </>
);

export type Tab = "problems" | "style" | "read" | "code" | "result";

/**
 * The panel under the editor, in the same card, in tabs: _Problems_ (lint's errors and
 * warnings on what the rules say), _Style_ (how the file is written,
 * decision 0041), _As read_ (each rule in words), _Code_ (each rule as a
 * save writes it, and what formatting changes, decision 0117) and _Result_
 * (the last test, decision 0043); a click on a finding goes to its line.
 */
export const ReadPanel: Component<{
  check?: CheckOut;
  checking: boolean;
  test: TestState;
  /** The dataset tested. */
  dataset?: string;
  tab: Tab;
  onTab: (tab: Tab) => void;
  /** Its height in pixels, set by the bar above it. */
  height: number;
  onGo: (line: number) => void;
  /** A finding's quick fix, if it has one. */
  fix?: (f: FindingOut) => Fix | undefined;
  /** A tested rule chosen in _Result_. */
  onRule: (rule: string) => void;
  /** The fields a test shows too. */
  columns?: Columns;
  /** A test's values shown whole (decision 0069). */
  reveal?: TestReveal;
  /** The text as typed, its file, and the same formatted (decision 0117). */
  code?: { text: string; file: string; formatted?: FormatOut & { of: string } };
}> = (props) => {
  const tab = () => props.tab;
  const setTab = (x: Tab) => props.onTab(x);
  const tested = () =>
    props.test.phase === "done" ? props.test.out.report?.rules.length : undefined;
  const findings = () => props.check?.findings ?? [];
  const problems = () => findings().filter((f) => !isStyle(f.code));
  const style = () => findings().filter((f) => isStyle(f.code));
  const tabs = (): { id: Tab; label: string; count?: number }[] => [
    { id: "problems", label: t("quality:editor.tabs.problems"), count: problems().length },
    { id: "style", label: t("quality:editor.tabs.style"), count: style().length },
    { id: "read", label: t("quality:editor.asRead"), count: props.check?.rules.length },
    ...(props.code
      ? [
          {
            id: "code" as Tab,
            label: t("quality:editor.tabs.code"),
            count: props.code.formatted?.rules.length,
          },
        ]
      : []),
    { id: "result", label: t("quality:editor.test.tab"), count: tested() },
  ];
  return (
    <section class="qd-panel" style={{ height: `${props.height}px` }}>
      <div class="qd-panel__tabs" role="tablist">
        <For each={tabs()}>
          {(x) => (
            <button
              type="button"
              role="tab"
              class="qd-panel__tab"
              aria-selected={tab() === x.id}
              onClick={() => setTab(x.id)}
            >
              {x.label}
              <Show when={x.count}>
                <span class="qd-panel__count">{x.count}</span>
              </Show>
            </button>
          )}
        </For>
        <Show when={props.checking || props.test.phase === "waiting"}>
          <span class="qd-hint qd-panel__status">
            <Show when={props.test.phase === "waiting"}>
              <Spiral class="qd-spiral-sm" />
            </Show>
            {props.checking ? t("quality:editor.checking") : t("quality:editor.test.testing")}
          </span>
        </Show>
      </div>
      <div class="qd-panel__body" role="tabpanel">
        {/* Kept while hidden: the rule, filter and page chosen stay. */}
        <div hidden={tab() !== "result"}>
          <ResultPane {...props} />
        </div>
        <Show when={tab() !== "result" && props.check}>
          {(c) => (
            <Switch>
              <Match when={tab() === "problems"}>
                <Findings
                  findings={problems()}
                  empty={t("quality:drafts.noErrors")}
                  onGo={props.onGo}
                  fix={props.fix}
                />
              </Match>
              <Match when={tab() === "style"}>
                <Findings
                  findings={style()}
                  empty={t("quality:editor.noStyle")}
                  onGo={props.onGo}
                />
              </Match>
              <Match when={tab() === "read"}>
                <RulesRead rules={c().rules} />
              </Match>
              <Match when={tab() === "code" && props.code}>
                {(code) => (
                  <CodeTab
                    text={code().text}
                    file={code().file}
                    formatted={code().formatted}
                    onGo={props.onGo}
                  />
                )}
              </Match>
            </Switch>
          )}
        </Show>
      </div>
    </section>
  );
};
