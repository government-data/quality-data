//! Loads out of range in the platform's bell (quality decision 0115, core
//! decision 0113): one notification per series, `PUT
//! /v1/notifications/quality:load-anomaly:<source>:<table>` as `notice`,
//! for whoever may view the source (`quality:ViewSources` on
//! `source/<s>`), linked to the source's monitoring; removed once the
//! series has no load out of range open. A core without the route (no
//! feature `notifications`: it answers 404) is not asked again for an hour.

use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use quality::load_watch::Direction;
use quality::load_watch::{LoadNotices, Notice};
use reqwest::Method;
use serde_json::{json, Value};

use crate::core::{Core, CoreError};

/// How long a core without notifications is left alone.
const RETRY_AFTER: Duration = Duration::from_secs(3600);
/// The longest key the core takes.
const MAX_KEY: usize = 200;

pub(crate) struct CoreNotices {
    core: Arc<Core>,
    missing_until: Mutex<Option<Instant>>,
}

impl CoreNotices {
    pub(crate) fn new(core: Arc<Core>) -> Self {
        Self {
            core,
            missing_until: Mutex::new(None),
        }
    }

    fn missing(&self) -> bool {
        let guard = self.missing_until.lock().expect("notices");
        guard.is_some_and(|t| Instant::now() < t)
    }

    fn mark_missing(&self) {
        *self.missing_until.lock().expect("notices") = Some(Instant::now() + RETRY_AFTER);
    }

    async fn send(&self, method: Method, key: &str, body: Option<&Value>) {
        if self.missing() {
            return;
        }
        let path = format!("/v1/notifications/{key}");
        match self.core.call(method, &path, body).await {
            Ok(_) => {}
            Err(CoreError::Answered(404 | 405, _)) => {
                tracing::info!("load watch: the core has no notifications: none for an hour");
                self.mark_missing();
            }
            Err(e) => tracing::warn!(key, cause = %e, "load watch: the bell was not told"),
        }
    }
}

/// The notification's key: `quality:load-anomaly:<source>:<table>`, every
/// character the core does not take as `~` and its hex, at most 200.
pub(crate) fn key(source: &str, table: &str) -> String {
    let mut out = String::from("quality:load-anomaly:");
    for (i, part) in [source, table].iter().enumerate() {
        if i > 0 {
            out.push(':');
        }
        for b in part.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-') {
                out.push(char::from(b));
            } else {
                out.push_str(&format!("~{b:02X}"));
            }
        }
    }
    if out.len() > MAX_KEY {
        out.truncate(MAX_KEY);
    }
    out
}

/// At most 200 characters, as the core takes a title.
fn title(s: String) -> String {
    if s.chars().count() <= 200 {
        return s;
    }
    let mut t: String = s.chars().take(199).collect();
    t.push('…');
    t
}

fn rows(n: f64) -> String {
    format!("{:.0}", n.max(0.0))
}

/// The notification's body.
pub(crate) fn body(n: &Notice) -> Value {
    let (es_dir, en_dir) = match n.direction {
        Direction::Up => ("más filas de las esperadas", "more rows than expected"),
        Direction::Down => ("menos filas de las esperadas", "fewer rows than expected"),
        Direction::Zero => ("ninguna fila", "no row"),
    };
    let range = n.band.map(|b| (rows(b.low), rows(b.high)));
    let (es_range, en_range) = match &range {
        Some((lo, hi)) => (
            format!(" (se esperaban entre {lo} y {hi})"),
            format!(" (expected {lo} to {hi})"),
        ),
        None => (String::new(), String::new()),
    };
    let (es_shift, en_shift) = if n.level_shift {
        (
            " Es la tercera seguida: la línea base empezó de nuevo con estas cargas.",
            " It is the third in a row: the baseline started again from these loads.",
        )
    } else {
        ("", "")
    };
    json!({
        "state": "notice",
        "title": {
            "es": title(format!("Carga fuera de rango: {} ({})", n.table, n.source)),
            "en": title(format!("Load out of range: {} ({})", n.table, n.source)),
        },
        "detail": {
            "es": format!("El corte {} de {} trajo {} filas: {es_dir}{es_range}.{es_shift}",
                n.cut, n.dataset, n.loaded),
            "en": format!("The cut {} of {} loaded {} rows: {en_dir}{en_range}.{en_shift}",
                n.cut, n.dataset, n.loaded),
        },
        "link": format!("/apps/quality/sources/{}/monitoring", n.source),
        "audience": { "action": quality::source_api::VIEW, "resource": format!("source/{}", n.source) },
    })
}

#[async_trait::async_trait]
impl LoadNotices for CoreNotices {
    async fn out_of_range(&self, n: &Notice) {
        let b = body(n);
        self.send(Method::PUT, &key(&n.source, &n.table), Some(&b))
            .await;
    }

    async fn cleared(&self, source: &str, table: &str) {
        self.send(Method::DELETE, &key(source, table), None).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality::load_watch::Band;

    #[test]
    fn a_key_holds_only_what_the_core_takes() {
        assert_eq!(
            key("sqlserver", "DMTransaccional.dbo.DetalladoOperaciones"),
            "quality:load-anomaly:sqlserver:DMTransaccional.dbo.DetalladoOperaciones"
        );
        let k = key("pw_flujo", "ventas año/2");
        assert!(k
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".:_~-".contains(&b)));
        assert!(key("s", &"x".repeat(500)).len() <= MAX_KEY);
    }

    #[test]
    fn the_body_says_what_came_and_what_was_expected() {
        let n = Notice {
            source: "sqlserver".into(),
            table: "DMBdAgencias.dbo.Asesores".into(),
            dataset: "asesores".into(),
            cut: "2026-12-24".parse().unwrap(),
            loaded: 12,
            band: Some(Band {
                low: 900.4,
                high: 1040.6,
            }),
            direction: Direction::Down,
            level_shift: false,
        };
        let b = body(&n);
        assert_eq!(b["state"], "notice");
        assert!(b["detail"]["es"]
            .as_str()
            .unwrap()
            .contains("entre 900 y 1041"));
        assert_eq!(b["audience"]["resource"], "source/sqlserver");
        assert_eq!(b["link"], "/apps/quality/sources/sqlserver/monitoring");
    }
}
