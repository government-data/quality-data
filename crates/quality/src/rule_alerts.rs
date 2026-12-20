//! The alert a rule written by hand is proposed (lint `QR021`: a rule with
//! no alert leaves whoever corrects the record without knowing what to
//! do). By check, from the catalog of dimensions (decision 0111, its
//! `alerts:`): quality's defaults with the entity's overrides of the
//! newest applied release, in the rules' language ([`RULES_LANGUAGE`]).
//! The rules editor writes it into a rule it adds for a field and offers
//! it as a quick fix where lint says a rule has none.

use std::collections::BTreeMap;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use contracts::Caller;
use quality_dimensions::{Catalog, Language};
use serde::Serialize;
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};

use crate::draft_api::VIEW;
use crate::proposal::RULES_LANGUAGE;
use crate::refusal::refuse;

/// `GET /quality/rules/alerts`.
pub fn routes(pool: Option<PgPool>) -> Router {
    Router::new()
        .route("/quality/rules/alerts", get(read))
        .with_state(pool)
}

/// The route's OpenAPI path and schema.
#[derive(Debug, OpenApi)]
#[openapi(paths(read), components(schemas(AlertsOut)))]
pub struct RuleAlertsDoc;

/// The alerts proposed by check.
#[derive(Debug, Serialize, ToSchema)]
pub struct AlertsOut {
    /// The language they are written in: the rules' (`es`).
    pub language: String,
    /// By check as the YAML writes it (`required`, `format`, …).
    pub checks: BTreeMap<String, String>,
}

/// The alerts `catalog` proposes, in the rules' language.
pub fn proposed(catalog: &Catalog) -> AlertsOut {
    AlertsOut {
        language: match RULES_LANGUAGE {
            Language::Es => "es",
            Language::En => "en",
        }
        .to_string(),
        checks: catalog.alerts(RULES_LANGUAGE),
    }
}

/// The alert proposed for a rule by its check, in the rules' language.
#[utoipa::path(get, path = "/quality/rules/alerts", operation_id = "quality_rule_alerts",
    tag = "rules",
    responses((status = 200, body = AlertsOut), (status = 401), (status = 403),
        (status = 503, description = "The entity's catalog could not be read")))]
async fn read(
    State(pool): State<Option<PgPool>>,
    Extension(caller): Extension<Caller>,
) -> Response {
    if !caller.can_some(VIEW) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    let catalog = match &pool {
        None => quality_dimensions::defaults(),
        Some(pool) => match crate::form_documents::catalog(pool).await {
            Ok(c) => c,
            Err(e) => {
                tracing::error!(error = %e, "rule alerts: the catalog of dimensions could not be read");
                return refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
            }
        },
    };
    Json(proposed(&catalog)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_say_what_confiar_writes_for_an_empty_field() {
        let out = proposed(&quality_dimensions::defaults());
        assert_eq!(out.language, "es");
        assert_eq!(out.checks["required"], "Campo vacío");
        assert_eq!(out.checks.len(), 15);
        assert!(out.checks.values().all(|a| !a.trim().is_empty()));
    }

    #[test]
    fn an_entity_override_is_what_is_proposed() {
        let c = quality_dimensions::load(Some(
            "alerts:\n  required: llenar\ntexts:\n  llenar: { es: \"Registre el dato\", en: \"Fill it in\" }\n",
        ))
        .unwrap();
        assert_eq!(proposed(&c).checks["required"], "Registre el dato");
    }
}
