//! A proposed validation as rule text (decision 0111, point 2): id
//! `MAP-<Field>-<check>`, `origin: { process: map }`, `cause: capture`,
//! `campaign: auto`, the alert in the installation's language.

use quality_dimensions::{Catalog, CheckSpec, FormatSpec, Language, PatternName};
use quality_proposal::Validation;
use quality_rules_model::{Dimension, Pattern};

use crate::text::quoted;

/// Which dimension a written rule counts in. **The one place to change
/// it** (a decision pending with the user, 2026-12-17): `Catalog` writes the
/// catalog's dimension (the measure the rule was proposed under) whenever
/// it differs from the pattern's; `Pattern` leaves every rule in its
/// pattern's dimension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleDimension {
    Catalog,
    Pattern,
}

/// The choice in force.
pub const RULE_DIMENSION: RuleDimension = RuleDimension::Catalog;

/// The `dimension:` a rule proposed under `proposed` with `pattern`
/// writes, if any.
pub fn written_dimension(proposed: Dimension, pattern: Pattern) -> Option<Dimension> {
    match RULE_DIMENSION {
        RuleDimension::Catalog if pattern.default_dimension() != Some(proposed) => Some(proposed),
        _ => None,
    }
}

/// The installation's patterns (`QUALITY_SEMANTIC_PATTERNS`) by kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternTexts {
    pub email: String,
    pub mobile: String,
    pub document: String,
    pub date: String,
    pub number: String,
    pub flag: String,
}

impl PatternTexts {
    pub fn get(&self, name: PatternName) -> &str {
        match name {
            PatternName::Email => &self.email,
            PatternName::Mobile => &self.mobile,
            PatternName::Document => &self.document,
            PatternName::Date => &self.date,
            PatternName::Number => &self.number,
            PatternName::Flag => &self.flag,
        }
    }
}

/// What rendering a rule needs besides the rule.
#[derive(Debug, Clone, Copy)]
pub struct RuleContext<'a> {
    pub catalog: &'a Catalog,
    pub language: Language,
    pub patterns: &'a PatternTexts,
}

/// The rule as a list item at `indent` spaces (`- id: …`).
pub fn rule_item(field: &str, v: &Validation, ctx: RuleContext<'_>, indent: usize) -> Vec<String> {
    let pad = " ".repeat(indent + 2);
    let pattern = v.spec.check.pattern();
    let mut out = vec![
        format!("{}- id: {}", " ".repeat(indent), quoted(&v.id)),
        format!("{pad}field: {}", quoted(field)),
        format!("{pad}check: {}", pattern.name()),
    ];
    match &v.spec.check {
        CheckSpec::Format(FormatSpec::Pattern(p)) => {
            out.push(format!("{pad}pattern: {}", quoted(ctx.patterns.get(*p))));
        }
        CheckSpec::Format(FormatSpec::Named(n)) => out.push(format!("{pad}named: {}", n.name())),
        CheckSpec::Range { min, max } => {
            for (key, bound) in [("min", min), ("max", max)] {
                if let Some(b) = bound {
                    out.push(format!("{pad}{key}: {}", quoted(b)));
                }
            }
        }
        CheckSpec::Required | CheckSpec::Unique => {}
    }
    if let Some(d) = written_dimension(v.dimension, pattern) {
        out.push(format!("{pad}dimension: {}", d.name()));
    }
    out.push(format!("{pad}severity: {}", v.spec.severity.name()));
    out.push(format!("{pad}cause: capture"));
    out.push(format!("{pad}campaign: auto"));
    let alert = ctx
        .catalog
        .text(&v.spec.alert, ctx.language)
        .unwrap_or_default();
    out.push(format!("{pad}alert: {}", quoted(alert)));
    out.push(format!("{pad}origin: {{ process: map }}"));
    out
}
