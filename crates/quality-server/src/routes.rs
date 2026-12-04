//! What quality-server serves, behind Traefik (decision 0107):
//!
//! | Path                 | What                                                 |
//! | -------------------- | ---------------------------------------------------- |
//! | `/quality/api/…`     | the people's API: the module's routes (`/quality/…`) |
//! | `/quality/…`         | the web, its files; any other page, its `index.html` |
//! | `/internal/…`        | the workers' routes (the internal entry point)       |
//! | `/health`            | the container's healthcheck                          |
//!
//! The people's API is nested under `/quality/api`, so the client calls
//! `/quality/api/quality/datasets` and the module sees `/quality/datasets`:
//! its pages and its routes never meet. Who calls and what they may do is
//! [`crate::people`]'s; without the core (a development server alone) the
//! people's API answers `503 people_not_configured`.

use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::{Json, Router};
use contracts::ModuleRegistry;
use quality_store::PgPool;
use serde_json::json;
use tower_http::services::{ServeDir, ServeFile};

use crate::people::People;

/// Where the module's route is (its manifest's `route.path`).
pub(crate) const ROUTE: &str = "/quality";

/// Where the web's built files are when `QUALITY_WEB_DIR` is unset (the
/// image's).
const WEB_DIR: &str = "/usr/share/quality/web";

/// The web's directory: `QUALITY_WEB_DIR`, or the image's.
pub(crate) fn web_dir() -> PathBuf {
    std::env::var("QUALITY_WEB_DIR")
        .ok()
        .filter(|d| !d.trim().is_empty())
        .map_or_else(|| PathBuf::from(WEB_DIR), PathBuf::from)
}

/// Every route of the server.
pub(crate) fn app(
    modules: &ModuleRegistry,
    pool: PgPool,
    web: &Path,
    people: Option<People>,
) -> Router {
    let site = ServeDir::new(web).fallback(ServeFile::new(web.join("index.html")));
    let api = match people {
        Some(people) => modules
            .user_router()
            .layer(axum::middleware::from_fn_with_state(
                people,
                crate::people::caller,
            )),
        None => Router::new().route("/{*path}", any(|| async { unconfigured() })),
    };
    modules
        .router(Router::new().route("/health", get(health)).with_state(pool))
        .nest(&format!("{ROUTE}/api"), api)
        .nest_service(ROUTE, site)
}

fn unconfigured() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({ "error": "people_not_configured" })),
    )
        .into_response()
}

/// `200` when the database answers, `503` otherwise.
async fn health(axum::extract::State(pool): axum::extract::State<PgPool>) -> StatusCode {
    match sqlx::query("SELECT 1").execute(&pool).await {
        Ok(_) => StatusCode::OK,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    /// A pool that never connects: these routes do not reach it.
    fn pool() -> PgPool {
        sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .unwrap()
    }

    fn web() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("quality-web-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("index.html"), "<html>quality</html>").unwrap();
        std::fs::write(dir.join("assets/app.js"), "app()").unwrap();
        dir
    }

    async fn get(app: &Router, path: &str) -> (StatusCode, String) {
        let r = app
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = r.status();
        let body = to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    #[tokio::test]
    async fn the_web_its_pages_and_the_peoples_api_never_meet() {
        let dir = web();
        let app = app(&crate::modules::registry(), pool(), &dir, None);
        assert_eq!(get(&app, "/quality/assets/app.js").await.1, "app()");
        // A page of the web is its index, whatever the route.
        for page in ["/quality/", "/quality/datasets", "/quality/rules/loans"] {
            assert_eq!(
                get(&app, page).await,
                (StatusCode::OK, "<html>quality</html>".into()),
                "{page}"
            );
        }
        let (status, body) = get(&app, "/quality/api/quality/datasets").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body.contains("people_not_configured"), "{body}");
        assert_eq!(get(&app, "/elsewhere").await.0, StatusCode::NOT_FOUND);
        std::fs::remove_dir_all(dir).ok();
    }
}
