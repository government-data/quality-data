//! Rules files formatted when the platform writes them (decision 0117):
//! the one helper every write path calls, and `POST /quality/rules/format`,
//! what the editor and the map form show (the text formatted, each rule's
//! code, what was left as written). Reading or importing a release never
//! formats: the entity's repository is not rewritten silently.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Extension, Json, Router};
use contracts::Caller;
use quality_rules::lint::{format_report, rules_code, Left};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

use crate::draft_api::VIEW;
use crate::refusal::refuse;

/// `yaml` as the platform writes a rules file: formatted, or as it is
/// when it does not read (lint says why).
pub fn formatted(yaml: &str) -> String {
    quality_rules::lint::format(yaml)
}

/// The rules files of a save, `(file, text)`, each formatted; `None`
/// (a file removed) stays.
pub fn formatted_files(files: &[(String, Option<String>)]) -> Vec<(String, Option<String>)> {
    files
        .iter()
        .map(|(f, t)| (f.clone(), t.as_deref().map(formatted)))
        .collect()
}

/// `POST /quality/rules/format`.
pub fn routes() -> Router {
    Router::new().route("/quality/rules/format", post(format))
}

#[derive(Debug, OpenApi)]
#[openapi(
    paths(format),
    components(schemas(FormatBody, FormatOut, RuleCodeOut, LeftOut))
)]
pub struct FormatDoc;

/// A rules file to format.
#[derive(Debug, Deserialize, ToSchema)]
pub struct FormatBody {
    pub yaml: String,
}

/// One rule's code, as the formatted file writes it.
#[derive(Debug, Serialize, ToSchema, PartialEq, Eq)]
pub struct RuleCodeOut {
    pub id: String,
    /// Its first line in the formatted text, 1-based.
    pub line: usize,
    pub code: String,
}

/// What the formatter left as written: `unreadable` (the file), or
/// `flow_rule` at `line`.
#[derive(Debug, Serialize, ToSchema, PartialEq, Eq)]
pub struct LeftOut {
    pub reason: String,
    pub line: Option<usize>,
}

/// A rules file formatted.
#[derive(Debug, Serialize, ToSchema, PartialEq, Eq)]
pub struct FormatOut {
    pub yaml: String,
    /// Whether formatting changed the text: what a save would change.
    pub changed: bool,
    pub rules: Vec<RuleCodeOut>,
    pub left: Vec<LeftOut>,
}

/// The output for `yaml`.
pub fn format_out(yaml: &str) -> FormatOut {
    let f = format_report(yaml);
    let rules = rules_code(&f.yaml)
        .into_iter()
        .map(|r| RuleCodeOut {
            id: r.id,
            line: r.line,
            code: r.code,
        })
        .collect();
    let left = f
        .left
        .iter()
        .map(|l| match l {
            Left::Unreadable => LeftOut {
                reason: "unreadable".into(),
                line: None,
            },
            Left::Rule { line } => LeftOut {
                reason: "flow_rule".into(),
                line: Some(*line),
            },
        })
        .collect();
    FormatOut {
        changed: f.yaml != yaml,
        yaml: f.yaml,
        rules,
        left,
    }
}

/// A rules file formatted as a save writes it (decision 0117), each rule's
/// code and what was left as written. Reads and writes no catalog.
#[utoipa::path(post, path = "/quality/rules/format", operation_id = "quality_format_rules",
    tag = "rules", request_body = FormatBody,
    responses((status = 200, body = FormatOut), (status = 401), (status = 403)))]
async fn format(Extension(caller): Extension<Caller>, Json(body): Json<FormatBody>) -> Response {
    if !caller.can_some(VIEW) {
        return refuse(StatusCode::FORBIDDEN, "forbidden");
    }
    Json(format_out(&body.yaml)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_formatted_with_each_rules_code() {
        let yaml = "dataset: d\nrules:\n  - field: \"x\"\n    id: A\n    check: required\n";
        let out = format_out(yaml);
        assert!(out.changed);
        assert_eq!(
            out.yaml,
            "dataset: d\nrules:\n  - id: A\n    field: x\n    check: required\n"
        );
        assert_eq!(out.rules.len(), 1);
        assert_eq!(out.rules[0].id, "A");
        assert_eq!(out.rules[0].code, "- id: A\n  field: x\n  check: required");
        assert!(out.left.is_empty());
        let again = format_out(&out.yaml);
        assert!(!again.changed);
    }

    #[test]
    fn what_does_not_read_is_left() {
        let out = format_out("rules: [\n");
        assert!(!out.changed);
        assert_eq!(out.left[0].reason, "unreadable");
    }
}
