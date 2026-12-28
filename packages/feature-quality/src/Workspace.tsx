import { createEffect, createSignal, on, Show, type Component } from "solid-js";
import type { createChecker } from "./checker";
import { marks, ruleLine } from "./editor";
import { t } from "./i18n";
import { ReadPanel, type Fix, type Tab } from "./ReadPanel";
import type { FindingOut } from "./api";
import { ColumnSplitter, createColumnShare } from "./ColumnSplitter";
import { ConsoleButton, ConsoleDock, docked } from "./Console";
import { createRuleTest, ruleAt, untestable } from "./ruleTest";
import { scopes } from "./reveal";
import { chooseColumns, columnsOf } from "./testColumns";
import type { createTidy } from "./tidy";
import { createPanelHeight, Splitter } from "./Splitter";
import { extendsNotes } from "./extending";
import { YamlEditor, type Testing } from "./YamlEditor";
import { proposedAlert, withAlert } from "./newRule";

/** A rule with no alert (`QR021`): the one its check proposes, written in. */
function alertFix(
  f: FindingOut,
  props: {
    text: string;
    alerts?: Record<string, string>;
    checker: ReturnType<typeof createChecker>;
    onReplace: (yaml: string) => void;
  },
): Fix | undefined {
  const p = proposedAlert(f, props.checker.check()?.rules ?? [], props.alerts);
  if (!p) return undefined;
  return {
    alert: p.alert,
    apply: () => {
      const yaml = withAlert(props.text, p.rule, p.alert);
      if (yaml !== undefined) props.onReplace(yaml);
    },
  };
}

/** A rule a list gave several of (`R-01.Field`) starts on its own line. */
function goToRule(text: string, id: string, onGo: (line: number) => void) {
  const at = ruleLine(text, id) ?? ruleLine(text, id.split(".")[0]);
  if (at) onGo(at);
}

/** _Test_, off with its reason for a file that cannot be tested. */
const testing = (cannot: "global" | "no_rules" | undefined, offered: Testing): Testing =>
  cannot ? { ...offered, can: false, why: t(`quality:editor.test.untestable.${cannot}`) } : offered;

/** The panel's height for a test's records, unless it was made taller. */
const RESULT_PX = 420;

/**
 * The editor and its panel in one card, a bar between them to give one
 * more room and the other less (decision 0019, _Rule_); _Test_ runs the
 * text as typed and shows what it found in _Result_ (0043).
 */
export const Workspace: Component<{
  dataset: string;
  file: string;
  shown: string;
  text: string;
  line?: number;
  schema?: Record<string, unknown>;
  checker: ReturnType<typeof createChecker>;
  tidy: ReturnType<typeof createTidy>;
  /** The alert proposed by check (lint `QR021`'s quick fix). */
  alerts?: Record<string, string>;
  onChange: (yaml: string) => void;
  /** The file replaced in the editor, as by a quick fix. */
  onReplace: (yaml: string) => void;
  onGo: (line: number) => void;
}> = (props) => {
  const panel = createPanelHeight();
  const columns = createColumnShare();
  let compare: HTMLDivElement | undefined;
  const [cursor, setCursor] = createSignal(1);
  const tester = createRuleTest(
    () => props.dataset,
    () => props.file,
  );
  // Back on a file tested before: its result first.
  const [tab, setTab] = createSignal<Tab>(tester.known ? "result" : "problems");
  const rule = () => ruleAt(props.text, cursor());
  // The global rules, or a file with no rule: nothing a test runs.
  const cannot = () => untestable(props.file, props.checker.check()?.rules.length);
  const runTest = () => {
    setTab("result");
    void tester.run(props.text, rule(), columnsOf(props.dataset));
  };
  let box: HTMLDivElement | undefined;
  // A result arrived: room for its records, never less than was chosen.
  createEffect(
    on(tester.test, (x) => {
      const room = Math.min(RESULT_PX, (box?.clientHeight ?? 600) - 160);
      if (x.phase === "done" && panel.height() < room) panel.set(room);
    }),
  );
  return (
    <div
      class="qd-compare"
      ref={compare}
      style={
        docked()
          ? {
              "grid-template-columns": `minmax(0, ${columns.share()}fr) auto minmax(0, ${1 - columns.share()}fr)`,
            }
          : undefined
      }
    >
      <div class="card qd-editing" ref={box}>
        <YamlEditor
          text={props.shown}
          marks={marks(props.text, props.checker.check()?.findings ?? [])}
          line={props.line}
          schema={props.schema}
          fields={props.checker.check()?.fields ?? []}
          notes={extendsNotes(props.checker.check()?.rules ?? [])}
          onTidy={props.tidy.run}
          canTidy={props.tidy.can()}
          tidyNote={props.tidy.stuck() ? t("quality:editor.tidyStuck") : undefined}
          testing={testing(cannot(), {
            run: runTest,
            can: !props.checker.blocked() && !tester.running(),
            rule: rule(),
          })}
          tools={<ConsoleButton />}
          onChange={props.onChange}
          onCursor={setCursor}
        />
        <Splitter
          height={panel.height()}
          max={() => (box?.clientHeight ?? 600) - 160}
          label={t("quality:editor.resize")}
          onResize={panel.set}
        />
        <ReadPanel
          check={props.checker.check()}
          checking={props.checker.checking()}
          test={tester.test()}
          dataset={props.dataset}
          reveal={{
            scope: scopes.dataset(props.dataset),
            onReveal: tester.showWhole,
            onMask: tester.mask,
          }}
          tab={tab()}
          onTab={setTab}
          height={panel.height()}
          onGo={props.onGo}
          fix={(f) => alertFix(f, props)}
          columns={{
            fields: props.checker.check()?.fields ?? [],
            chosen: columnsOf(props.dataset),
            onChoose: (fields) => {
              chooseColumns(props.dataset, fields);
              runTest();
            },
          }}
          onRule={(id) => goToRule(props.text, id, props.onGo)}
          code={{ text: props.text, file: props.file, formatted: props.checker.formatted() }}
        />
      </div>
      <Show when={docked()}>
        <ColumnSplitter
          share={columns.share()}
          box={() => compare}
          label={t("quality:console.resize")}
          onResize={columns.set}
        />
      </Show>
      <ConsoleDock />
    </div>
  );
};
