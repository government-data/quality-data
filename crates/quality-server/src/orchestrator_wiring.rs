//! The module's calls to the orchestrator (decision 0090, rulings 92(a),
//! 97, 100 and 103; decision 0107): under `ORCHESTRATOR_INTERNAL_URL`
//! (`https://<master>/modules/orchestrator/internal` by default, the
//! master as `CORE_URL` names it), with the master's machine certificate
//! and a token of the module's machine client for the audience
//! `orchestrator` (`ORCHESTRATOR_AUDIENCE`). At start, the module's
//! processes and tasks (decision 0118: `PUT …/module-flows`, a process per
//! source and a task per dataset, [`quality::orchestrator_flows`]), declared
//! again when they change (looked at every 30 seconds, and at once when a
//! job names one not declared yet) and at least every 10 minutes; an
//! orchestrator without that route (404) gets the old single flow (`POST
//! …/core-flow {engine: trino, line: -, timeout_secs}`). Both tried until
//! taken. Then every two seconds the jobs a person asked for and the cuts
//! a person opened, not handed over yet, start their chains (`POST
//! …/chains {job_id, steps, flow?, labels?}`).
//!
//! Gold's install (the ruling of 2026-12-01 on gap B): every minute, the
//! module that provides `sql-query` and its version, as the core's
//! `/v1/modules` lists them, name the install that is due; it is queued
//! once, and the hand-over gives it to the orchestrator.

use std::sync::Arc;
use std::time::Duration;

use quality::catalog::Catalog;
use quality::chain_starts::{hand_over, ChainTask, Chains};
use quality::schedules_api::Step;
use quality_store::PgPool;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::core::token::CoreToken;
use crate::core::Core;

/// Each run of the module's flow times out after this, unless
/// `ORCHESTRATOR_CORE_FLOW_TIMEOUT` (seconds) says otherwise.
const FLOW_TIMEOUT_SECS: u64 = 3600;

/// The capability of the engine gold lives in.
const QUERY_ENGINE: &str = "sql-query";

/// A declaration's body without its processes' permissions.
fn without_permissions(body: &Value) -> Value {
    let mut body = body.clone();
    if let Some(folders) = body["folders"].as_array_mut() {
        for f in folders {
            if let Some(f) = f.as_object_mut() {
                f.remove("permission");
            }
        }
    }
    body
}

/// What the orchestrator did with a declaration.
enum Declared {
    Taken,
    /// No such route: an orchestrator older than decision 0118.
    NotKnown,
    Failed,
}

/// How often the topology is read again, in hand-over rounds (2 s each).
const TOPOLOGY_ROUNDS: u32 = 15;

/// How often, in rounds, a declaration is tried again while the old flow
/// is in use (10 minutes).
const LEGACY_ROUNDS: u32 = 300;

/// Chains on the old flow read per page, and pages per declaration.
const STRAY_PAGE: u32 = 200;
const STRAY_PAGES: u32 = 50;

/// The longest a declaration is not sent again.
const DECLARE_EVERY: Duration = Duration::from_secs(600);

struct Orchestrator {
    http: reqwest::Client,
    /// `…/modules/orchestrator/internal`, no trailing `/`.
    base: String,
    flow_timeout: u64,
    token: CoreToken,
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

impl Orchestrator {
    async fn post(&self, path: &str, body: &Value) -> Result<reqwest::Response, String> {
        let token = self
            .token
            .get()
            .await
            .ok_or("no token for the orchestrator")?;
        crate::core::with_request_id(
            self.http
                .post(format!("{}{path}", self.base))
                .bearer_auth(token),
        )
        .json(body)
        .send()
        .await
        .map_err(|e| format!("the orchestrator: {}", e.without_url()))
    }

    async fn put(&self, path: &str, body: &Value) -> Result<reqwest::Response, String> {
        let token = self
            .token
            .get()
            .await
            .ok_or("no token for the orchestrator")?;
        crate::core::with_request_id(
            self.http
                .put(format!("{}{path}", self.base))
                .bearer_auth(token),
        )
        .json(body)
        .send()
        .await
        .map_err(|e| format!("the orchestrator: {}", e.without_url()))
    }

    async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<reqwest::Response, String> {
        let token = self
            .token
            .get()
            .await
            .ok_or("no token for the orchestrator")?;
        crate::core::with_request_id(
            self.http
                .get(format!("{}{path}", self.base))
                .query(query)
                .bearer_auth(token),
        )
        .send()
        .await
        .map_err(|e| format!("the orchestrator: {}", e.without_url()))
    }

    /// Moves the chains left on the old flow that `topology` places without
    /// doubt to their tasks ([`quality::orchestrator_strays`]), a page at a
    /// time; an orchestrator without the route (404) is left as it is.
    async fn adopt_strays(&self, topology: &quality::orchestrator_flows::Topology) {
        let mut after: Option<String> = None;
        let mut adopted = 0u64;
        let mut left = 0u64;
        for _ in 0..STRAY_PAGES {
            let mut query = vec![("limit", STRAY_PAGE.to_string())];
            if let Some(a) = &after {
                query.push(("after", a.clone()));
            }
            let page: Value = match self.get("/module-flows/strays", &query).await {
                Ok(r) if r.status().is_success() => r.json().await.unwrap_or(Value::Null),
                Ok(r) if r.status().as_u16() == 404 => return,
                Ok(r) => {
                    tracing::warn!(
                        status = r.status().as_u16(),
                        "chains on the old flow: not read"
                    );
                    return;
                }
                Err(e) => {
                    tracing::warn!("chains on the old flow: {e}");
                    return;
                }
            };
            let strays = page["strays"].as_array().cloned().unwrap_or_default();
            let mut claims = Vec::new();
            for st in &strays {
                let steps = st["steps"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                match quality::orchestrator_strays::claim(topology, steps) {
                    Some((key, labels)) => claims.push(json!({
                        "chain_id": st["chain_id"], "key": key, "labels": labels
                    })),
                    None => left += 1,
                }
            }
            if !claims.is_empty() {
                let body = json!({ "owner": quality::orchestrator_flows::OWNER, "claims": claims });
                match self.post("/module-flows/strays", &body).await {
                    Ok(r) if r.status().is_success() => {
                        let done: Value = r.json().await.unwrap_or(Value::Null);
                        adopted += done["adopted"].as_u64().unwrap_or(0);
                    }
                    Ok(r) => {
                        tracing::warn!(
                            status = r.status().as_u16(),
                            "chains on the old flow: not moved"
                        );
                        return;
                    }
                    Err(e) => {
                        tracing::warn!("chains on the old flow: {e}");
                        return;
                    }
                }
            }
            match page["next"].as_str() {
                Some(n) => after = Some(n.to_string()),
                None => break,
            }
        }
        if adopted > 0 {
            tracing::info!(adopted, left, "chains on the old flow moved to their tasks");
        }
    }

    /// Asks the orchestrator to forget the deleted sources' processes
    /// ([`quality::orchestrator_forgets`]), after a declaration retired
    /// their tasks; one still open is asked again next time. An
    /// orchestrator without the route (404) keeps them as retired ones.
    async fn forget_deleted(
        &self,
        pool: &PgPool,
        topology: &quality::orchestrator_flows::Topology,
    ) {
        let keys = match quality::orchestrator_forgets::pending(pool).await {
            Ok(k) if k.is_empty() => return,
            Ok(k) => k,
            Err(e) => {
                tracing::warn!("the deleted sources' processes: {e}");
                return;
            }
        };
        let body = json!({ "owner": quality::orchestrator_flows::OWNER, "folders": keys });
        let answer = match self.post("/module-flows/forget", &body).await {
            Ok(r) if r.status().is_success() => r.json::<Value>().await.unwrap_or(Value::Null),
            Ok(r) if r.status().as_u16() == 404 => {
                tracing::debug!("the orchestrator forgets no process: kept as retired ones");
                return;
            }
            Ok(r) => {
                tracing::warn!(
                    status = r.status().as_u16(),
                    "the deleted sources' processes: not forgotten"
                );
                return;
            }
            Err(e) => {
                tracing::warn!("the deleted sources' processes: {e}");
                return;
            }
        };
        let declared: Vec<String> = topology.folders.iter().map(|(k, _)| k.clone()).collect();
        let settled = quality::orchestrator_forgets::settled(&answer, &declared);
        if let Err(e) = quality::orchestrator_forgets::done(pool, &settled).await {
            tracing::warn!("the deleted sources' processes: {e}");
            return;
        }
        if !settled.is_empty() {
            tracing::info!(processes = ?settled, kept_open = ?answer["kept_open"],
                "the deleted sources' processes are gone from the orchestrator");
        }
    }

    /// Asks the orchestrator to forget the setups whose work is gone
    /// ([`quality::setup_forgets`]): a dataset deleted with its lake
    /// tables, a source with its catalogs. An orchestrator without the
    /// route (404) is asked again later; meanwhile a cut whose tables are
    /// missing prepares them anyway ([`quality::prepare_check`]).
    async fn forget_setups(&self, pool: &PgPool) {
        let pending = match quality::setup_forgets::pending(pool).await {
            Ok(p) if p.is_empty() => return,
            Ok(p) => p,
            Err(e) => {
                tracing::warn!("the setups to forget: {e}");
                return;
            }
        };
        let body = quality::setup_forgets::body(&pending);
        match self.post("/setups/forget", &body).await {
            Ok(r) if r.status().is_success() => {
                let answer: Value = r.json().await.unwrap_or(Value::Null);
                if let Err(e) = quality::setup_forgets::done(pool, &pending).await {
                    tracing::warn!("the setups to forget: {e}");
                    return;
                }
                tracing::info!(forgotten = ?answer["forgotten"], newer = ?answer["newer"],
                    "setups forgotten by the orchestrator: their next chains run them again");
            }
            Ok(r) if r.status().as_u16() == 404 => {
                tracing::debug!("the orchestrator forgets no setup: asked again later");
            }
            Ok(r) => {
                tracing::warn!(
                    status = r.status().as_u16(),
                    "the setups to forget: not taken"
                );
            }
            Err(e) => tracing::warn!("the setups to forget: {e}"),
        }
    }

    /// Declares the module's processes and tasks. An orchestrator that
    /// takes no `permission` on a process (older than decision 0118's
    /// permissions: it refuses the field, 422) gets them without it, logged:
    /// there whoever sees its flows sees every process.
    async fn declare(&self, body: &Value) -> Declared {
        let mut answer = self.put("/module-flows", body).await;
        if let Ok(r) = answer {
            answer = if r.status().as_u16() == 422 {
                let text = r.text().await.unwrap_or_default();
                if text.contains("unknown field `permission`") {
                    tracing::warn!(
                        "the orchestrator takes no permission on processes: declared without \
                         them, so whoever sees its flows sees every process"
                    );
                    self.put("/module-flows", &without_permissions(body)).await
                } else {
                    let why: String = text.chars().take(300).collect();
                    tracing::warn!(
                        status = 422,
                        error = %why,
                        "the module's processes and tasks: not taken"
                    );
                    return Declared::Failed;
                }
            } else {
                Ok(r)
            };
        }
        match answer {
            Ok(r) if r.status().is_success() => {
                let done: Value = r.json().await.unwrap_or(Value::Null);
                let changed = ["made", "changed", "retired", "deleted"]
                    .iter()
                    .any(|k| done[*k].as_u64().unwrap_or(0) > 0);
                if changed {
                    tracing::info!(
                        made = done["made"].as_u64(),
                        changed = done["changed"].as_u64(),
                        retired = done["retired"].as_u64(),
                        deleted = done["deleted"].as_u64(),
                        kept_open = done["kept_open"].as_u64(),
                        "the module's processes and tasks are in the orchestrator"
                    );
                }
                Declared::Taken
            }
            Ok(r) if r.status().as_u16() == 404 => Declared::NotKnown,
            Ok(r) => {
                let status = r.status().as_u16();
                let body: Value = r.json().await.unwrap_or(Value::Null);
                tracing::warn!(
                    status,
                    error = body["error"].as_str(),
                    detail = body["detail"].as_str(),
                    "the module's processes and tasks: not taken"
                );
                Declared::Failed
            }
            Err(e) => {
                tracing::warn!("the module's processes and tasks: {e}");
                Declared::Failed
            }
        }
    }

    /// Makes the module's flow, or finds it made; `false` to try again.
    async fn flow(&self) -> bool {
        let body = json!({ "engine": "trino", "line": "-", "timeout_secs": self.flow_timeout });
        match self.post("/core-flow", &body).await.map(|r| r.status()) {
            Ok(s) if s.is_success() => {
                tracing::info!(
                    status = s.as_u16(),
                    "the module's flow is in the orchestrator"
                );
                true
            }
            Ok(s) if s.as_u16() == 409 => {
                tracing::error!("the module's flow: the orchestrator has another flow core/chains");
                true
            }
            Ok(s) => {
                tracing::warn!(status = s.as_u16(), "the module's flow: not made yet");
                false
            }
            Err(e) => {
                tracing::warn!("the module's flow: {e}");
                false
            }
        }
    }
}

#[async_trait::async_trait]
impl Chains for Orchestrator {
    async fn start(
        &self,
        job: Uuid,
        steps: &[Step],
        task: Option<&ChainTask>,
    ) -> Result<String, String> {
        let mut body = json!({ "job_id": job, "steps": steps });
        if let Some(t) = task {
            body["flow"] = quality::orchestrator_flows::flow_ref(&t.key);
            body["labels"] = Value::Object(t.labels.clone());
        }
        let res = self.post("/chains", &body).await?;
        let status = res.status();
        if status.as_u16() == 409 {
            quality::orchestrator_flows::ask_redeclare();
            return Err(format!(
                "the orchestrator answered {status}: its task is declared again"
            ));
        }
        if !status.is_success() {
            return Err(format!("the orchestrator answered {status}"));
        }
        let body: Value = res.json().await.map_err(|e| e.without_url().to_string())?;
        body.get("chain_id")
            .and_then(|c| {
                c.as_str()
                    .map(str::to_owned)
                    .or_else(|| Some(c.to_string()))
            })
            .filter(|c| !c.is_empty() && c != "null")
            .ok_or_else(|| "the orchestrator answered no chain_id".to_string())
    }
}

/// Starts the hand-over, gold's install and the retries of deleted
/// campaigns' removals from gold, with the core.
pub(crate) fn spawn(core: &Arc<Core>, pool: &PgPool, catalog: Option<Arc<dyn Catalog>>) {
    let base = var("ORCHESTRATOR_INTERNAL_URL").or_else(|| {
        core.host()
            .map(|h| format!("https://{h}/modules/orchestrator/internal"))
    });
    let Some(base) = base else {
        return;
    };
    let audience = var("ORCHESTRATOR_AUDIENCE").unwrap_or_else(|| "orchestrator".into());
    let orchestrator = Orchestrator {
        http: core.http.clone(),
        base: base.trim_end_matches('/').to_owned(),
        flow_timeout: var("ORCHESTRATOR_CORE_FLOW_TIMEOUT")
            .and_then(|v| v.parse().ok())
            .filter(|t| (1..=86_400).contains(t))
            .unwrap_or(FLOW_TIMEOUT_SECS),
        token: CoreToken::new(
            core.http.clone(),
            &core.issuer,
            core.client.clone(),
            &audience,
        ),
    };
    hand_over_loop(orchestrator, pool.clone(), catalog);
    let (core, pool) = (core.clone(), pool.clone());
    let layers = crate::layers_wiring::CoreLayers(core.clone());
    let lake: std::sync::Arc<dyn quality::files_api::LakeFiles> = std::sync::Arc::new(
        crate::lake_files_wiring::LakeObjects::over_core(core.clone()),
    );
    let tables = crate::lake_wiring::CoreLake(core.clone());
    let own = quality::gold_repair::gold_tables(
        quality_rules_trino::install_gold_tables()
            .iter()
            .map(|s| s.sql.as_str()),
    );
    tokio::spawn(async move {
        loop {
            // Deleted files sources' lake objects, until none is left.
            if let Err(e) = quality::files_source_delete::retry_due(&pool, &lake).await {
                tracing::warn!("removing deleted files sources' lake objects: {e}");
            }
            match quality::campaigns::progress::retry_forgets(&pool).await {
                Ok(jobs) => {
                    for job in jobs {
                        tracing::info!(%job, "a deleted campaign's removal from gold queued again");
                    }
                }
                Err(e) => tracing::warn!("queueing deleted campaigns' removals again: {e}"),
            }
            match quality::dataset_delete::retry_gold(&pool).await {
                Ok(jobs) => {
                    for job in jobs {
                        tracing::info!(%job, "a deleted dataset's removal from gold queued again");
                    }
                }
                Err(e) => tracing::warn!("queueing deleted datasets' removals again: {e}"),
            }
            // An install that failed on a gold table Trino cannot read:
            // made again when it is empty (2026-12-24).
            repair_gold(&pool, &tables, &own).await;
            drop_retired_gold(&pool, &tables).await;
            match core.get("/v1/modules").await {
                Ok(v) => {
                    // The layers buckets go into what gold is installed for
                    // (decision 0114, layers per bucket); not known now, no
                    // install is queued this minute.
                    let layers = quality::layers_install::LakeLayers::buckets(&layers).await;
                    if let Err(e) = &layers {
                        tracing::warn!("gold's install: {e}");
                    }
                    let layers = without_retired(&pool, layers).await;
                    let catalogs = quality_jobs::layers_layout();
                    let due = layers.ok().and_then(|l| {
                        let v = due(&v["modules"])?;
                        Some((
                            quality::layers_install::version(&v, &l, &catalogs),
                            quality::layers_install::parameters(&l, &catalogs),
                        ))
                    });
                    if let Some((version, params)) = due {
                        match quality::gold_install::queue_if_due(&pool, &version, &params).await {
                            Ok(Some(job)) => tracing::info!(%job, version, "gold's install queued"),
                            Ok(None) => {}
                            Err(e) => tracing::warn!("queueing gold's install: {e}"),
                        }
                    }
                }
                Err(e) => tracing::warn!("gold's install: the installed modules: {e}"),
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    });
}

/// Declares the module's processes and tasks (or makes the old flow), then
/// hands jobs over every two seconds, declaring again when due or asked.
fn hand_over_loop(orchestrator: Orchestrator, handing: PgPool, catalog: Option<Arc<dyn Catalog>>) {
    tokio::spawn(async move {
        let mut tasks = Tasks::default();
        let mut failed = 0;
        loop {
            match tasks
                .declare(&orchestrator, &handing, catalog.as_deref())
                .await
            {
                Some(Declared::Taken) => break,
                Some(Declared::NotKnown) | None => {
                    if orchestrator.flow().await {
                        break;
                    }
                }
                // Refused (a name a person's folder has): the old flow,
                // and the declaration tried again every 10 minutes.
                Some(Declared::Failed) => {
                    failed += 1;
                    if failed >= 3 && orchestrator.flow().await {
                        break;
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
        let mut round: u32 = 0;
        loop {
            round = round.wrapping_add(1);
            let due = round.is_multiple_of(TOPOLOGY_ROUNDS);
            let asked = quality::orchestrator_flows::take_redeclare();
            let retry = !tasks.taken && round.is_multiple_of(LEGACY_ROUNDS);
            if (tasks.taken && (due || asked)) || retry {
                tasks.forced = asked;
                tasks
                    .declare(&orchestrator, &handing, catalog.as_deref())
                    .await;
            }
            if let Err(e) = hand_over(&handing, &orchestrator, catalog.as_deref()).await {
                tracing::warn!("handing jobs to the orchestrator: {e}");
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

/// The module's processes and tasks as last declared (decision 0118).
#[derive(Default)]
struct Tasks {
    references: quality::orchestrator_flows_read::References,
    /// The last declaration taken, and when.
    sent: Option<(String, std::time::Instant)>,
    /// Whether the orchestrator takes declarations.
    taken: bool,
    /// Asked for: the same declaration is sent again after 30 seconds.
    forced: bool,
}

impl Tasks {
    /// Reads the topology and declares it when it changed or is due; `None`
    /// when it could not be read (no catalog: the old flow).
    async fn declare(
        &mut self,
        orchestrator: &Orchestrator,
        pool: &PgPool,
        catalog: Option<&dyn Catalog>,
    ) -> Option<Declared> {
        let catalog = catalog?;
        let topology =
            match quality::orchestrator_flows_read::read(pool, catalog, &mut self.references).await
            {
                Ok(t) => t,
                Err(e) => {
                    tracing::warn!("the module's processes and tasks were not read: {e}");
                    return if self.taken {
                        Some(Declared::Failed)
                    } else {
                        None
                    };
                }
            };
        let body = topology.declaration("trino", "-", orchestrator.flow_timeout);
        let text = body.to_string();
        let every = if self.forced {
            Duration::from_secs(30)
        } else {
            DECLARE_EVERY
        };
        let fresh = self
            .sent
            .as_ref()
            .is_some_and(|(t, at)| *t == text && at.elapsed() < every);
        if fresh {
            orchestrator.forget_deleted(pool, &topology).await;
            orchestrator.forget_setups(pool).await;
            return Some(Declared::Taken);
        }
        let declared = orchestrator.declare(&body).await;
        if matches!(declared, Declared::Taken) {
            self.sent = Some((text, std::time::Instant::now()));
            self.taken = true;
            orchestrator.adopt_strays(&topology).await;
            orchestrator.forget_deleted(pool, &topology).await;
            orchestrator.forget_setups(pool).await;
            quality::orchestrator_flows::set_current(Some(topology));
        }
        Some(declared)
    }
}

/// The layers buckets less those whose leftovers were deleted, so every
/// bucket's views stop reading them before their gold goes
/// ([`quality::bucket_leftovers`]).
async fn without_retired(
    pool: &PgPool,
    layers: Result<Vec<quality::layers_install::LayersBucket>, String>,
) -> Result<Vec<quality::layers_install::LayersBucket>, String> {
    let mut l = layers?;
    match quality::bucket_leftovers::retired(pool).await {
        Ok(retired) => {
            l.retain(|b| !retired.contains(&b.bucket));
            Ok(l)
        }
        Err(e) => {
            tracing::warn!("gold's install: the retired buckets: {e}");
            Err(e.to_string())
        }
    }
}

/// Retired layers buckets' gold dropped once an install done without them
/// ([`quality::bucket_leftovers::drop_retired_gold`]).
async fn drop_retired_gold(pool: &PgPool, tables: &crate::lake_wiring::CoreLake) {
    match quality::bucket_leftovers::drop_retired_gold(pool, tables).await {
        Ok(buckets) if !buckets.is_empty() => {
            tracing::info!(
                ?buckets,
                "retired layers buckets' gold dropped: they may be unmarked"
            )
        }
        Ok(_) => {}
        Err(e) => tracing::warn!("dropping retired layers buckets' gold: {e}"),
    }
}

/// gold's table that an install could not read made again when empty
/// ([`quality::gold_repair::sweep`]).
async fn repair_gold(
    pool: &PgPool,
    tables: &crate::lake_wiring::CoreLake,
    own: &std::collections::BTreeSet<String>,
) {
    match quality::gold_repair::sweep(pool, tables, own).await {
        Ok(quality::gold_repair::Swept::Remade {
            table,
            buckets,
            install,
        }) => tracing::info!(
            table,
            ?buckets,
            ?install,
            "gold's install queued again after a table was made again"
        ),
        Ok(_) => {}
        Err(e) => tracing::warn!("a gold table Trino cannot read: {e}"),
    }
}

/// The install due now, if a query engine is installed.
fn due(modules: &Value) -> Option<String> {
    let engine = modules.as_array()?.iter().find(|m| {
        m["provides"]
            .as_array()
            .is_some_and(|p| p.iter().any(|c| c.as_str() == Some(QUERY_ENGINE)))
    })?;
    Some(quality::gold_install::version(
        engine["name"].as_str()?,
        engine["version"].as_str()?,
        &quality_jobs::gold_layout(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn golds_own_tables_are_read_from_its_install() {
        let own = quality::gold_repair::gold_tables(
            quality_rules_trino::install_gold_tables()
                .iter()
                .map(|s| s.sql.as_str()),
        );
        assert!(own.contains("run_summary"), "{own:?}");
        assert!(own.len() > 3, "{own:?}");
        assert!(!own.iter().any(|t| t.starts_with("v_")), "no view: {own:?}");
    }

    #[test]
    fn the_query_engine_is_whoever_provides_sql_query() {
        let lake = json!({ "name": "lake-rustfs", "version": "1.0.0", "provides": ["lake"] });
        let engine =
            json!({ "name": "query-trino", "version": "0.1.4", "provides": ["sql-query"] });
        assert_eq!(due(&json!([lake])), None);
        let version = due(&json!([lake, engine])).unwrap();
        assert!(version.contains("query-trino"), "{version}");
    }

    #[test]
    fn an_older_orchestrator_gets_the_processes_without_permissions() {
        let body = json!({ "owner": "quality", "folders": [
            { "key": "platform", "name": "p",
              "permission": { "action": "quality:ViewSources", "resource": "source/*" } }
        ], "flows": [] });
        let plain = without_permissions(&body);
        assert_eq!(
            plain["folders"][0],
            json!({ "key": "platform", "name": "p" })
        );
        assert_eq!(plain["owner"], "quality");
    }
}
