//! A bundle's two step forms (decision 0090, amendment A1): a statement
//! that runs only when an earlier count showed rows, and typed `{{name}}`
//! tokens the job runner fills from earlier one-row answers. Only decimal
//! integers are ever written into SQL.

use serde::{Deserialize, Serialize};

use super::{is_statement_id, Expect};

/// The count a statement waits on: `after` names an earlier statement
/// whose answer is one row of one `bigint`; when it is 0 the statement is
/// skipped and reported `skipped`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnlyIfRows {
    pub after: String,
}

/// The types a placeholder may carry: decimal integers, and text only for
/// an entity lookup's typed document (decision 0090, rulings 81 and 102).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceholderType {
    /// An Iceberg snapshot id: `[0-9]{1,19}`.
    SnapshotId,
    /// A `bigint`: `-?[0-9]{1,19}`.
    Bigint,
    /// A person's typed document, from the run's document route, written
    /// as a quoted literal: 1 to 64 characters, no control character.
    /// Allowed only in an `entity_key` bundle, never filled from an answer.
    Text,
    /// The findings key (decision 0090, ruling of 2026-12-01 on gap B):
    /// 32 bytes as 64 lower-case hex digits from the run's secrets channel,
    /// written as a `varbinary` literal `X'…'`. Allowed only in an
    /// `install` bundle, in its one write, never filled from an answer.
    Key,
    /// A domains read's outcome (decision 0097), from its statement's
    /// `domain` column: the job runner writes it as `VALUES` rows
    /// `('<domain>', <resolves>, '<reason>', <checked_at>)`, and skips a
    /// write that holds it when the read gave no domain. Allowed only in a
    /// `domains` bundle, only in a write; never filled by the core.
    Domains,
    /// A layers bucket's query-engine key (decision 0114, layers per
    /// bucket), from the run's secrets channel by the placeholder's own
    /// name, written as a quoted literal of `[A-Za-z0-9+/=._-]`, 1 to 256.
    /// Allowed only in an `install` bundle, only into a statement with no
    /// rows (`CREATE CATALOG`), never filled from an answer.
    Secret,
}

/// Where a placeholder's value comes from: a column of the one-row answer
/// of an earlier statement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaceholderFrom {
    pub statement: String,
    pub column: String,
}

/// A `{{name}}` token the job runner fills (amendment A1): the pinned
/// snapshot read at run time (point 8.8) and carried to later reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placeholder {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: PlaceholderType,
    /// None for a [`PlaceholderType::Text`], which no answer fills.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<PlaceholderFrom>,
}

impl PlaceholderType {
    /// Whether the job runner may write `value` in place of the token.
    pub fn takes(self, value: &str) -> bool {
        let digits = match self {
            Self::SnapshotId => value,
            Self::Bigint => value.strip_prefix('-').unwrap_or(value),
            Self::Text => {
                return (1..=64).contains(&value.chars().count())
                    && !value.chars().any(char::is_control);
            }
            Self::Domains => return false,
            Self::Secret => {
                return (1..=256).contains(&value.len())
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"+/=._-".contains(&b));
            }
            Self::Key => {
                return value.len() == 64
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            }
        };
        (1..=19).contains(&digits.len())
            && digits.bytes().all(|b| b.is_ascii_digit())
            && value.parse::<i64>().is_ok()
    }
}

/// The `{{name}}` tokens of `sql`, in order; `None` when a `{{` is not a
/// well formed token, so no stray braces reach the runner.
pub fn tokens(sql: &str) -> Option<Vec<&str>> {
    let mut out = Vec::new();
    let mut rest = sql;
    loop {
        let Some(at) = rest.find("{{") else {
            return (!rest.contains("}}")).then_some(out);
        };
        let after = &rest[at + 2..];
        let end = after.find("}}")?;
        let name = &after[..end];
        if rest[..at].contains("}}") || !is_statement_id(name) {
            return None;
        }
        out.push(name);
        rest = &after[end + 2..];
    }
}

/// `sql` with each token written as its value, as the job runner fills it;
/// `None` for a token without a value the type takes. One pass from left
/// to right: each token is written at its own place, and a value written
/// is never read again (a text may hold `{{x}}`).
pub fn fill(sql: &str, values: &[(&Placeholder, &str)]) -> Option<String> {
    tokens(sql)?;
    let mut out = String::with_capacity(sql.len());
    let mut rest = sql;
    while let Some(at) = rest.find("{{") {
        let after = &rest[at + 2..];
        let end = after.find("}}")?;
        let name = &after[..end];
        let (p, v) = values.iter().find(|(p, _)| p.name == name)?;
        if !p.ty.takes(v) {
            return None;
        }
        out.push_str(&rest[..at]);
        match p.ty {
            PlaceholderType::Text => {
                out.push('\'');
                out.push_str(&v.replace('\'', "''"));
                out.push('\'');
            }
            PlaceholderType::Key => {
                out.push_str("X'");
                out.push_str(v);
                out.push('\'');
            }
            PlaceholderType::Secret => {
                out.push('\'');
                out.push_str(v);
                out.push('\'');
            }
            _ => out.push_str(v),
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Some(out)
}

/// A read of one row whose `column` is a `bigint`.
pub(super) fn one_row_column(e: &Expect, column: &str) -> bool {
    matches!(e, Expect::Rows { columns, max_rows: 1 }
        if columns.iter().any(|(n, t)| n == column && t == "bigint"))
}

/// A read of one row of one `bigint`: a count.
pub(super) fn is_count_read(e: &Expect) -> bool {
    matches!(e, Expect::Rows { columns, max_rows: 1 }
        if columns.len() == 1 && columns[0].1 == "bigint")
}

#[cfg(test)]
mod tests {
    use super::super::{Bundle, BundleStatement, RunAs};
    use super::*;

    fn read(id: &str, column: &str) -> BundleStatement {
        BundleStatement {
            id: id.into(),
            sql: format!("SELECT 1 AS {column}"),
            expects: Expect::Rows {
                columns: vec![(column.into(), "bigint".into())],
                max_rows: 1,
            },
            run_as: RunAs::Job,
            reads_source: false,
            only_if_rows: None,
            lock: None,
            needs: None,
        }
    }

    fn delete(id: &str, sql: &str, after: Option<&str>) -> BundleStatement {
        BundleStatement {
            id: id.into(),
            sql: sql.into(),
            expects: Expect::delete(),
            run_as: RunAs::Job,
            reads_source: false,
            only_if_rows: after.map(|a| OnlyIfRows { after: a.into() }),
            lock: None,
            needs: None,
        }
    }

    fn snapshot() -> Placeholder {
        Placeholder {
            name: "silver_snapshot".into(),
            ty: PlaceholderType::SnapshotId,
            from: Some(PlaceholderFrom {
                statement: "pin".into(),
                column: "snapshot".into(),
            }),
        }
    }

    fn bundle(placeholders: Vec<Placeholder>, statements: Vec<BundleStatement>) -> Bundle {
        Bundle {
            job_id: "j".into(),
            kind: "evaluate".into(),
            dataset: Some("loans".into()),
            cut: None,
            attempt: 1,
            run_id: None,
            run_seq: None,
            catalog_commit: None,
            compiler_version: "t".into(),
            placeholders,
            statements,
        }
    }

    const PINNED: &str = "DELETE FROM t FOR VERSION AS OF {{silver_snapshot}} WHERE x = 1";

    #[test]
    fn a_guarded_delete_and_a_filled_token_are_well_formed() {
        let b = bundle(
            vec![snapshot()],
            vec![
                read("pin", "snapshot"),
                read("count", "n"),
                delete("drop", PINNED, Some("count")),
            ],
        );
        assert!(b.well_formed());
        let json = b.canonical();
        assert!(json.contains(
            "\"placeholders\":[{\"name\":\"silver_snapshot\",\"type\":\"snapshot_id\",\
             \"from\":{\"statement\":\"pin\",\"column\":\"snapshot\"}}],\"statements\":"
        ));
        assert!(json.contains("\"only_if_rows\":{\"after\":\"count\"}"));
        let plain = bundle(vec![], vec![read("pin", "snapshot")]);
        assert!(!plain.canonical().contains("placeholders"));
        assert!(!plain.canonical().contains("only_if_rows"));
    }

    #[test]
    fn a_later_non_count_or_unknown_guard_is_refused() {
        let later = bundle(
            vec![],
            vec![
                delete("drop", "DELETE FROM t", Some("count")),
                read("count", "n"),
            ],
        );
        assert!(!later.well_formed(), "a guard after the statement");
        let not_count = bundle(
            vec![],
            vec![
                delete("first", "DELETE FROM t", None),
                delete("drop", "DELETE FROM t", Some("first")),
            ],
        );
        assert!(!not_count.well_formed(), "a guard that is no count");
        let unknown = bundle(vec![], vec![delete("drop", "DELETE FROM t", Some("x"))]);
        assert!(!unknown.well_formed());
    }

    #[test]
    fn undeclared_late_or_text_tokens_are_refused() {
        let undeclared = bundle(vec![], vec![delete("drop", PINNED, None)]);
        assert!(!undeclared.well_formed());
        let late = bundle(
            vec![snapshot()],
            vec![delete("drop", PINNED, None), read("pin", "snapshot")],
        );
        assert!(!late.well_formed(), "filled from a later answer");
        let mut wrong_column = snapshot();
        wrong_column.from.as_mut().unwrap().column = "other".into();
        let b = bundle(
            vec![wrong_column],
            vec![read("pin", "snapshot"), delete("drop", PINNED, None)],
        );
        assert!(!b.well_formed(), "a column the answer has not");
        let twice = bundle(vec![snapshot(), snapshot()], vec![read("pin", "snapshot")]);
        assert!(!twice.well_formed());
        for sql in ["{{ x }}", "{{X}}", "a }} b", "{{x", "{{x}} }}"] {
            assert_eq!(tokens(sql), None, "{sql}");
        }
        assert_eq!(tokens("a {{x}} b {{y_1}}"), Some(vec!["x", "y_1"]));
    }

    #[test]
    fn only_decimal_integers_fill_a_token() {
        let p = snapshot();
        assert_eq!(
            fill(PINNED, &[(&p, "8273645512309")]).as_deref(),
            Some("DELETE FROM t FOR VERSION AS OF 8273645512309 WHERE x = 1")
        );
        for v in ["", "-1", "1 OR 1=1", "12345678901234567890", "1e5", "0x1"] {
            assert_eq!(fill(PINNED, &[(&p, v)]), None, "{v}");
        }
        assert!(PlaceholderType::Bigint.takes("-9223372036854775808"));
        assert!(!PlaceholderType::Bigint.takes("9223372036854775808"));
        assert!(!PlaceholderType::Bigint.takes("-"));
        assert_eq!(fill(PINNED, &[]), None, "a token without its value");
    }

    #[test]
    fn a_text_is_written_as_one_quoted_literal() {
        let p = Placeholder {
            name: "document".into(),
            ty: PlaceholderType::Text,
            from: None,
        };
        let sql = "SELECT to_utf8({{document}})";
        assert_eq!(
            fill(sql, &[(&p, "10 2'3")]).as_deref(),
            Some("SELECT to_utf8('10 2''3')")
        );
        for v in ["", "a\nb", &"9".repeat(65)] {
            assert_eq!(fill(sql, &[(&p, v)]), None, "{v:?}");
        }
    }

    fn text(name: &str) -> Placeholder {
        Placeholder {
            name: name.into(),
            ty: PlaceholderType::Text,
            from: None,
        }
    }

    #[test]
    fn a_filled_value_is_never_read_again_as_a_token() {
        let (a, b) = (text("a"), text("b"));
        assert_eq!(
            fill("SELECT {{a}}, {{b}}", &[(&a, "{{b}}"), (&b, "x")]).as_deref(),
            Some("SELECT '{{b}}', 'x'")
        );
    }

    /// A text value that may itself look like tokens.
    fn value() -> impl proptest::strategy::Strategy<Value = String> {
        use proptest::prelude::*;
        let piece = prop_oneof![
            Just("x"),
            Just("{{a}}"),
            Just("{{b}}"),
            Just("'"),
            Just("}")
        ];
        proptest::collection::vec(piece, 1..6).prop_map(|p| p.concat())
    }

    proptest::proptest! {
        #[test]
        fn each_token_is_filled_once_at_its_own_place(
            parts in proptest::collection::vec(("[a-z ,()]{0,6}", 0usize..2), 0..6),
            tail in "[a-z ,()]{0,6}",
            va in value(),
            vb in value(),
        ) {
            let (a, b) = (text("a"), text("b"));
            let quoted = |v: &str| format!("'{}'", v.replace('\'', "''"));
            let (mut sql, mut want) = (String::new(), String::new());
            for (lit, which) in &parts {
                let (name, v) = if *which == 0 { ("a", &va) } else { ("b", &vb) };
                sql.push_str(&format!("{lit}{{{{{name}}}}}"));
                want.push_str(&format!("{lit}{}", quoted(v)));
            }
            sql.push_str(&tail);
            want.push_str(&tail);
            proptest::prop_assert_eq!(fill(&sql, &[(&a, &va), (&b, &vb)]), Some(want));
        }
    }
}
