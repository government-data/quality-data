# AGENTS.md

Instructions for coding agents working in this repository
(`government-data/quality-data`). It started on 2026-12-04 as a copy of the
core's, with what was not data quality removed (core decision 0107).

## What this is

The quality module: datasets, rules by pattern, cuts, indicators, campaigns
and the catalog on Dolt, on Rust (`quality-server`) and SolidJS (the web
under `/quality`). It is a module like any other, installed and updated by
`quality-sdk`'s agent beside the core, which every module requires.

**It shares no code with the core and depends on none of its crates.** The
two meet at run time only: the manifest (`module.yaml`), the core's OIDC and
its `/v1` API, Traefik's forward authentication for the people's routes,
and the core's events. A change in the core must never break this
repository's build.

The design lives in the **decisions**: those written before the split
(0001–0107) under the core's `docs/decisions/`, the module's own from here
on under this repository's `docs/decisions/`. **`docs/` is internal:
ignored by git, never committed, pushed or published.** Ask for it if your
checkout lacks it.

## Before you change anything

1. **Find the decision.** Every feature belongs to a decision. Read its
   **Decision** and its **Implementation** section: it names the crates,
   tables, routes, steps and the test that says it is done.
2. **Follow the decision; do not redesign it in code.** If the code needs
   something the decision does not say, or contradicts it, stop and say so.
   An accepted decision changes only through a new record; a **proposed** one
   can be edited.
3. **Verify external behaviour first.** Before building on what Iceberg,
   RustFS, Trino or Dolt do, write or run a script in `tools/verify/`
   and record the result in the decision (date, version, what was found).

## Architecture patterns

- **Layering** (enforced by the dependencies each crate opts into, see the
  root `Cargo.toml`): `quality-server` is the composition root; `quality`
  holds the use cases and routes; `quality-store` its storage (PostgreSQL,
  Dolt, sealing).
- **Ports and adapters.** The module declares traits for what it needs of
  the outside (the catalog, the lake, the core's accounts and mail); the
  adapters live in `quality-store` or `quality-server`. What the core
  provides is reached over HTTP with the module's machine client, never
  linked.
- **The module through `contracts`.** `crates/quality` implements
  `contracts::Module`: its own migrations, its own router, registered by
  `quality-server`. Its routes for people (`user_router`) get a
  `contracts::Caller`: they ask it what the caller may do and audit through
  it, and never see a session. They are described by `utoipa` annotations;
  `quality-server openapi` writes `openapi.json`.
- **Pure crates stay pure.** The rule language does no I/O: it takes YAML
  and returns lint findings, a tree, SQL and text. It is one crate per stage
  (`quality-rules-model` → `-tree` → `-compile`, then SQL, lint, explain),
  each depending only on the stages before it; `quality-rules` gathers them.
- **Rules reach an engine only through `quality-rules`.** Never write engine
  SQL for a rule by hand. The same tree gives Trino's SQL and the
  explanation; Trino is the engine (decision 0090). DuckDB's SQL from the
  same tree remains only for the tests of `quality-rules-lint` and
  `quality-rules-sql`.
- **Rule semantics are fixed** (decision 0033): empty is `NULL`, blank or only
  spaces including U+00A0; other patterns skip empty values; regular
  expressions are anchored; dates compare with the cut (`:cut`), never today;
  results are three-valued (`NULL` does not apply, `TRUE` fails, `FALSE`
  passes).
- **Jobs are idempotent.** Every job can run twice: commits carry the job id
  and watermark, reports can be repeated.
- **Job runners pull.** Nothing pushes to a job runner: the orchestrator's
  engine runners claim runs and ask the module for each run's signed bundle
  over mTLS, holding no long-lived secret.

## Data rules

- **One installation is one organisation**: no tenant anywhere.
- **The module's own database.** Its schema is `quality`, from one baseline
  (`crates/quality/migrations/0001_baseline.sql`); nothing reads or writes
  the core's schema. What the module keeps of the core (the time zone, its
  events, the worker machines) is in its own tables, filled from the core's
  API.
- **Migrations only add.** `cargo xtask migrations` rejects drops, renames,
  type changes and new required columns; those go later, marked
  `-- contract: vX.Y.Z no longer uses it`.
- **No personal data** in logs, notices, metrics, test fixtures, examples or
  documentation. Use synthetic rows. Values from sources are shown only
  behind `quality:ViewPersonalData`, and every view is audited.
- **Secrets** never go in the repository, a log or a commit. Configuration
  reads `*_FILE` for secrets; credentials are dynamic (decision 0030).
- **Never real cloud accounts** in development or tests: AWS is emulated by
  Floci (quality-sdk's `tools/dev/platform.sh`).
- **RustFS is never used as root** after installation; use the platform's
  admin user and STS.

## Language

**English only. Nothing in Spanish**, with the exceptions at the end:

- Code, identifiers, file and directory names, commands and flags,
  configuration keys and paths.
- Comments, documentation, decisions, READMEs.
- Logs, commit messages, branch names, pull requests and issues.

**Exceptions: text for the people who use the product.** The interface's
translations (`crates/texts` on the server, `packages/i18n` on the web, with
English keys) and the user guide (the `docs` module, its own repository) are
in Spanish and English. No user-facing string literals in code.

Spanish left in code or comments from the original repository is translated
to English when its file is touched.

## Size limits

Decision 0034. Targets, then hard limits that fail CI:

- **Rust file** 400, hard 800 lines; **TypeScript file** 300, hard 600
  (`cargo xtask sizes`, ESLint `max-lines`).
- **Function** 60, hard 100 lines (Clippy `too_many_lines`, ESLint
  `max-lines-per-function`).
- **Test files** 800, no hard limit: split by use case. Generated files are
  exempt.
- **A change**: at most about 400 diff lines without generated files, one
  step of a decision's Implementation at a time.
- **Rules**: a rules file up to 30 rules or 300 lines, split by field group;
  a draft to approve up to 25 changed rules; large lists as CSV.

Above the target, split when you touch it. Never add an exception to
`crates/xtask/sizes-exceptions.txt` or a new `TODO(0034)` allow: split
instead.

## Checks before a commit

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo xtask migrations
cargo xtask sizes
pnpm run lint && pnpm run format:check && pnpm run test && pnpm run build
pnpm run gen:api && git diff --exit-code -- openapi.json packages/api-client/src/schema.ts
```

A change to the API regenerates `openapi.json` and the client in the same
commit.

## Pull requests and versions

- Every pull request targets `main`; never stack one on another's branch
  (a stacked squash merge lands in its base branch, not in `main`). Merge
  only with `gh pr merge --auto --squash`, through the merge queue.
- **`version.txt` changes only in a release pull request** (the user's
  ruling of 2026-11-30): a change does not touch it. Many changes in
  parallel all edited that one line, so each merge left the others in
  conflict and two versions shipped under one number. Right before a tag,
  one pull request named "Release X.Y.Z" sets it; the tag `vX.Y.Z` must
  match it (`release.yml` checks).

## Documentation with the code

- Update the decision's **Implementation** section and the **roadmap** state
  in the same change (they are local files under `docs/`, not part of the
  commit).
- A new decision follows the sections of the index: Context, Decision,
  Implementation, Consequences, Open or Verification.

## Do not

- Do not write engine SQL for rules, or a second evaluator of rules.
- Do not add a message broker, a second metrics store or a new service a
  decision does not name: the services' metrics go to Mimir through Alloy
  (0071), the machines' metrics to Mimir through Alloy (0072).
- Do not weaken a test, a lint or a check to make it pass.
- Do not copy data from a cooperative into the repository, a fixture or a
  prompt.
- Do not commit anything under `docs/`, nor copy or link a decision's content
  in code, comments or pull requests; name it by number ("decision 0033").

## Architecture

- all task always with subagents opus
- subagents always run with reasoning effort medium
- fable is orcherstator

## Builds on this machine

This machine is WSL with 16 GB and one disk. Builds saturate the disk's
reads and writes: on 2026-11-14 two sessions building at once, with a
four-node verification running, hung the disk and the machine restarted.
Every agent follows these rules, with no exception for "a quick check":

- **One build at a time, on the whole machine.** Before any `cargo` or
  `pnpm` command, check that no compiler is running (`pgrep -x rustc`,
  `pgrep -x cc1plus`) and wait if one is. Another session's build counts.
  Never use `pgrep -f`: it matches its own shell.
- **Every `cargo` and `pnpm` command goes through `~/.local/bin/capped`**,
  and `cargo` with `-j 2`.
- **Never `--workspace`.** Build, test and lint one crate at a time
  (`-p <crate>`), only the crates the change touches. Integration tests
  that start PostgreSQL run with `--test-threads=2`.
- **Never trigger a rebuild of DuckDB without need.** Only the tests of
  `quality-rules-lint` and `quality-rules-sql` link it, and `libduckdb-sys`
  compiles from source for half an hour or more and is what loads the disk
  most. Do not run `cargo clean`, do not delete a `target` directory, do
  not change features, profiles or `RUSTFLAGS`, and do not create a new
  `target` directory (a new worktree or `CARGO_TARGET_DIR`) unless the
  user asked for it.
- **Verification scripts (`tools/verify/`) run alone**: never while a
  build runs, and one script at a time. Those that start several
  containers (a lake pool, replication) are the heaviest.
- **Clean up what you start.** Remove your `qd-verify-…` containers,
  networks and volumes when a script ends, also when it fails; give them
  no restart policy that outlives the script, or remove them in a trap.
  Leftovers start again by themselves after a restart of the machine.
- **If the machine slows down** (load above 8 in `uptime`, or a command
  that does not answer), stop your own build by its PID and tell the user;
  do not start anything else.
