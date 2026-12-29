//! The map form (decision 0111, layer e): the service and the API between
//! the browser and the form's pure layers.
//!
//! - [`sample`]: a map job's profile, kept until the form is published.
//! - [`dto`]: the wire's words, built from the engine's domain values.
//! - [`choices`]: what the person chose for a new table, and the
//!   proposal it leaves.
//! - [`publish`]: a new table written (live or draft) and its first cut.
//! - [`editor`]: a mapped dataset read as the form shows it, and a change
//!   set saved on it.
//! - [`dashboard`]: the dataset's own dashboard, written to gold by a job.
//! - [`owners`]: the «Tablero de {{owners}}» control.
//! - [`check`]: a save's files linted as an approval lints them.
//! - [`basic`]: every mapped field's basic rules, as the form proposes them.
//! - [`key_check`]: how unique a chosen key is, counted in the engine.
//! - [`api`]: the routes.
//!
//! The engine (`quality-proposal`) proposes, the writer
//! (`quality-map-writer`) writes; nothing here knows the files' layout.

pub mod api;
pub mod basic;
pub mod check;
pub mod choices;
pub mod dashboard;
pub mod dto;
pub mod editor;
pub mod key_check;
pub mod owners;
pub mod publish;
pub mod sample;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

/// A refusal of the form's routes: `{"error", "detail"}`. The detail names
/// what does not hold (a column, a lint finding's file and code), never a
/// value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub status: StatusCode,
    pub error: &'static str,
    pub detail: Vec<String>,
    /// More of the body's members, beside `error` and `detail`.
    pub more: serde_json::Map<String, serde_json::Value>,
}

impl Refused {
    pub fn new(status: StatusCode, error: &'static str) -> Self {
        Self {
            status,
            error,
            detail: Vec::new(),
            more: serde_json::Map::new(),
        }
    }

    /// The members of `object` (a JSON object) added to the body.
    #[must_use]
    pub fn naming(mut self, object: serde_json::Value) -> Self {
        if let serde_json::Value::Object(m) = object {
            self.more.extend(m);
        }
        self
    }

    #[must_use]
    pub fn with(mut self, what: &str) -> Self {
        self.detail.push(what.to_string());
        self
    }

    #[must_use]
    pub fn with_all(mut self, what: Vec<String>) -> Self {
        self.detail.extend(what);
        self
    }
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        if self.status.is_server_error() {
            tracing::warn!(
                status = self.status.as_u16(),
                cause = self.error,
                "request refused"
            );
        }
        let mut body = if self.detail.is_empty() {
            json!({ "error": self.error })
        } else {
            json!({ "error": self.error, "detail": self.detail })
        };
        if let Some(b) = body.as_object_mut() {
            for (k, v) in self.more {
                b.entry(k).or_insert(v);
            }
        }
        (self.status, Json(body)).into_response()
    }
}

/// The request's language, as the catalog's texts are kept.
pub fn language() -> quality_dimensions::Language {
    match texts::current() {
        texts::Language::En => quality_dimensions::Language::En,
        texts::Language::Es => quality_dimensions::Language::Es,
    }
}

#[cfg(test)]
mod tests;
