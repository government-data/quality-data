//! The converter engine (decision 0114, point 6): the module registers in
//! the orchestrator as engine `files`, line `-`, with the one kind
//! `convert` (engine-port/1, under `ORCHESTRATOR_INTERNAL_URL` with the
//! master's certificate and a token for the audience `orchestrator`, as
//! the module's other calls there), claims a files cut's `convert` step,
//! renews its lease while it works and finishes it with its counts or its
//! class. `QUALITY_CONVERTER=off` leaves it out.
//!
//! The orchestrator crates are not a dependency: the few shapes of the
//! port are written here as JSON.

use std::sync::Arc;
use std::time::Duration;

use chrono::NaiveDate;
use quality::files_convert::Failed;
use quality::files_convert_run::{Converter, Counts};
use serde_json::{json, Value};

use crate::core::token::CoreToken;
use crate::core::Core;

/// The engine the converter is in the orchestrator.
const ENGINE: &str = quality::source_kind::CONVERTER_ENGINE;

/// Waits between claims that found nothing.
const IDLE: Duration = Duration::from_secs(2);

struct Port {
    http: reqwest::Client,
    base: String,
    token: CoreToken,
    runner: String,
}

/// A claimed step, as the port hands it.
#[derive(Debug)]
struct Claimed {
    run: String,
    kind: String,
    lease: String,
    dataset: Option<String>,
    cut: Option<NaiveDate>,
}

impl Claimed {
    fn of(v: &Value) -> Option<Self> {
        let p = &v["parameters"];
        Some(Self {
            run: v["run"].as_str()?.to_owned(),
            kind: v["kind"].as_str()?.to_owned(),
            lease: v["lease"].as_str()?.to_owned(),
            dataset: p["dataset"].as_str().map(str::to_owned),
            cut: p["cut"].as_str().and_then(|c| c.parse().ok()),
        })
    }
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

impl Port {
    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: &Value,
    ) -> Result<reqwest::Response, String> {
        let token = self
            .token
            .get()
            .await
            .ok_or("no token for the orchestrator")?;
        crate::core::with_request_id(
            self.http
                .request(method, format!("{}{path}", self.base))
                .bearer_auth(token),
        )
        .json(body)
        .send()
        .await
        .map_err(|e| format!("the orchestrator: {}", e.without_url()))
    }

    /// Registers the engine; `false` to try again.
    async fn register(&self) -> bool {
        let schema = json!({
            "type": "object",
            "properties": { "dataset": { "type": "string" }, "cut": { "type": "string" } },
            "required": ["dataset", "cut"],
        });
        let body = json!({
            "engine": ENGINE, "line": "-", "engine_version": env!("CARGO_PKG_VERSION"),
            "port": 1, "kinds": [{ "name": quality::files_convert::KIND, "parameters": schema }],
            "concurrency": 1,
        });
        let path = format!("/engines/{ENGINE}/-");
        match self.send(reqwest::Method::PUT, &path, &body).await {
            Ok(r) if r.status().is_success() => {
                tracing::info!(
                    engine = ENGINE,
                    "the converter is registered in the orchestrator"
                );
                true
            }
            Ok(r) => {
                tracing::warn!(
                    status = r.status().as_u16(),
                    "the converter: not registered yet"
                );
                false
            }
            Err(e) => {
                tracing::warn!("the converter: not registered yet: {e}");
                false
            }
        }
    }

    /// A step to run, none, or the error (`Err(true)`: register again).
    async fn claim(&self) -> Result<Option<Claimed>, bool> {
        let path = format!("/engines/{ENGINE}/-/claim");
        let body = json!({ "runner": self.runner });
        let res = self
            .send(reqwest::Method::POST, &path, &body)
            .await
            .map_err(|e| {
                tracing::warn!("the converter: claiming: {e}");
                false
            })?;
        match res.status().as_u16() {
            204 => Ok(None),
            200 => {
                let v: Value = res.json().await.map_err(|_| false)?;
                Ok(Claimed::of(&v))
            }
            404 => Err(true),
            s => {
                tracing::warn!(status = s, "the converter: claiming");
                Err(false)
            }
        }
    }

    /// Renews the lease; `false` when the run is to stop (cancelled, or
    /// the lease lost).
    async fn renew(&self, run: &str, lease: &str) -> bool {
        let path = format!("/runs/{run}/renew");
        match self
            .send(reqwest::Method::POST, &path, &json!({ "lease": lease }))
            .await
        {
            Ok(r) if r.status().is_success() => {
                let v: Value = r.json().await.unwrap_or_default();
                v["action"].as_str() != Some("cancel")
            }
            Ok(r) if r.status().as_u16() == 409 => false,
            Ok(_) | Err(_) => true,
        }
    }

    async fn finish(&self, c: &Claimed, outcome: &Result<Counts, Failed>, cancelled: bool) {
        let body = match (outcome, cancelled) {
            (_, true) => json!({ "lease": c.lease, "state": "cancelled" }),
            (Ok(counts), false) => {
                json!({ "lease": c.lease, "state": "succeeded", "counts": counts })
            }
            (Err(f), false) => {
                json!({ "lease": c.lease, "state": "failed", "error_class": f.class })
            }
        };
        let path = format!("/runs/{}/finish", c.run);
        for _ in 0..5 {
            match self.send(reqwest::Method::POST, &path, &body).await {
                Ok(r) if r.status().is_success() || r.status().as_u16() == 409 => return,
                Ok(r) => tracing::warn!(run = c.run, status = r.status().as_u16(), "finishing"),
                Err(e) => tracing::warn!(run = c.run, "finishing: {e}"),
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }

    /// Runs a claimed step while renewing its lease.
    async fn work(&self, converter: &Converter, c: Claimed) {
        let (Some(dataset), Some(cut), true) = (
            c.dataset.clone(),
            c.cut,
            c.kind == quality::files_convert::KIND,
        ) else {
            let f = Failed::new("parameters_invalid", "not a convert of a dataset's cut");
            self.finish(&c, &Err(f), false).await;
            return;
        };
        let (conv, run) = (converter.clone(), c.run.clone());
        let mut job = tokio::spawn(async move { conv.run(&run, &dataset, cut).await });
        let mut tick = tokio::time::interval(Duration::from_secs(30));
        tick.tick().await;
        loop {
            tokio::select! {
                done = &mut job => {
                    let outcome = done.unwrap_or_else(|_| {
                        Err(Failed::new("converter_unavailable", "the conversion stopped"))
                    });
                    self.finish(&c, &outcome, false).await;
                    return;
                }
                _ = tick.tick() => {
                    if !self.renew(&c.run, &c.lease).await {
                        job.abort();
                        tracing::warn!(run = c.run, "a conversion stopped: cancelled or its lease lost");
                        self.finish(&c, &Ok(Counts::new()), true).await;
                        return;
                    }
                }
            }
        }
    }
}

/// Starts the converter with the core, when a catalog and the lake are there.
pub(crate) fn spawn(core: &Arc<Core>, converter: Option<Converter>) {
    if var("QUALITY_CONVERTER").as_deref() == Some("off") {
        return;
    }
    let Some(converter) = converter else {
        return;
    };
    let base = var("ORCHESTRATOR_INTERNAL_URL").or_else(|| {
        core.host()
            .map(|h| format!("https://{h}/modules/orchestrator/internal"))
    });
    let Some(base) = base else {
        return;
    };
    let audience = var("ORCHESTRATOR_AUDIENCE").unwrap_or_else(|| "orchestrator".into());
    let port = Port {
        http: core.http.clone(),
        base: base.trim_end_matches('/').to_owned(),
        token: CoreToken::new(
            core.http.clone(),
            &core.issuer,
            core.client.clone(),
            &audience,
        ),
        runner: format!("quality-converter-{}", uuid::Uuid::new_v4().simple()),
    };
    tokio::spawn(async move {
        loop {
            while !port.register().await {
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
            loop {
                match port.claim().await {
                    Ok(Some(c)) => port.work(&converter, c).await,
                    Ok(None) => tokio::time::sleep(IDLE).await,
                    Err(true) => break,
                    Err(false) => tokio::time::sleep(Duration::from_secs(10)).await,
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claim_reads_its_run_lease_and_cut() {
        let v = json!({
            "run": "r1", "flow": "core/chains", "kind": "convert", "attempt": 1,
            "timeout_secs": 3600, "lease": "l1", "lease_until": "2026-12-20T00:00:00Z",
            "resume": null, "parameters": { "dataset": "movs", "cut": "2026-12-20" },
        });
        let c = Claimed::of(&v).unwrap();
        assert_eq!((c.run.as_str(), c.lease.as_str()), ("r1", "l1"));
        assert_eq!(c.dataset.as_deref(), Some("movs"));
        assert_eq!(c.cut, Some("2026-12-20".parse().unwrap()));
        assert!(Claimed::of(&json!({ "run": "r" })).is_none());
    }
}
