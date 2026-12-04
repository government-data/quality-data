//! What a person may do with the module's actions, as the core's
//! `/v1/iam/effective` answers it (decision 0107): everything (the `admin`
//! role) or the person's statements that speak of the module's actions,
//! with their resources. Evaluated here as the core's IAM evaluates them
//! (deny unless a statement allows, an explicit deny wins; `*` stands for
//! any run of characters), so the module checks an action on one of its own
//! resources (`source/core`) without asking again.

use serde::Deserialize;
use serde_json::Value;

/// Allow or deny.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub(crate) enum Effect {
    Allow,
    Deny,
}

/// One statement, its actions and resources as patterns.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Statement {
    pub(crate) effect: Effect,
    pub(crate) actions: Vec<String>,
    pub(crate) resources: Vec<String>,
}

impl Statement {
    fn speaks_of(&self, action: &str) -> bool {
        self.actions.iter().any(|p| glob(p, action))
    }
}

/// What a person holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Held {
    pub(crate) everything: bool,
    pub(crate) statements: Vec<Statement>,
}

impl Held {
    /// From `/v1/iam/effective`'s answer; `None` if it is not one.
    pub(crate) fn from_effective(v: &Value) -> Option<Self> {
        Some(Self {
            everything: v.get("everything")?.as_bool()?,
            statements: serde_json::from_value(v.get("statements")?.clone()).ok()?,
        })
    }

    /// Whether `action` on `resource` is allowed.
    pub(crate) fn can(&self, action: &str, resource: &str) -> bool {
        if self.everything {
            return true;
        }
        let mut allowed = false;
        for s in &self.statements {
            if s.speaks_of(action) && s.resources.iter().any(|r| glob(r, resource)) {
                match s.effect {
                    Effect::Deny => return false,
                    Effect::Allow => allowed = true,
                }
            }
        }
        allowed
    }

    /// Whether `action` is allowed on some resource: an allow speaks of it
    /// and no deny covers every resource.
    pub(crate) fn can_some(&self, action: &str) -> bool {
        if self.everything {
            return true;
        }
        let denied_everywhere = self.statements.iter().any(|s| {
            s.effect == Effect::Deny && s.speaks_of(action) && s.resources.iter().any(|r| r == "*")
        });
        !denied_everywhere
            && self
                .statements
                .iter()
                .any(|s| s.effect == Effect::Allow && s.speaks_of(action))
    }

    /// Whether `action` is allowed on every resource of `kind`, those to
    /// come included: allowed on all (`*` or `<kind>/*`) and denied on none
    /// of them (decision 0064).
    pub(crate) fn can_every(&self, action: &str, kind: &str) -> bool {
        if self.everything {
            return true;
        }
        let all_of_kind = |r: &str| r == "*" || r == format!("{kind}/*");
        let prefix = format!("{kind}/");
        let mut all = false;
        for s in self.statements.iter().filter(|s| s.speaks_of(action)) {
            for r in &s.resources {
                match s.effect {
                    Effect::Deny if all_of_kind(r) || r.starts_with(&prefix) => return false,
                    Effect::Allow if all_of_kind(r) => all = true,
                    _ => {}
                }
            }
        }
        all
    }
}

/// Whether `text` matches `pattern`, where `*` stands for any run of
/// characters (none included). Case-sensitive.
pub(crate) fn glob(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while j < t.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && p[i] == t[j] {
            i += 1;
            j += 1;
        } else if let Some((si, sj)) = star {
            i = si + 1;
            j = sj + 1;
            star = Some((si, sj + 1));
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn held(statements: Value) -> Held {
        Held::from_effective(&json!({ "everything": false, "statements": statements })).unwrap()
    }

    #[test]
    fn a_deny_wins_and_nothing_is_allowed_unless_a_statement_says() {
        let h = held(json!([
            { "effect": "Allow", "actions": ["quality:ManageSources"], "resources": ["source/BD_*"] },
            { "effect": "Deny", "actions": ["quality:*"], "resources": ["source/BD_PROD"] },
        ]));
        assert!(h.can("quality:ManageSources", "source/BD_TEST"));
        assert!(!h.can("quality:ManageSources", "source/BD_PROD"));
        assert!(!h.can("quality:ViewSources", "source/BD_TEST"));
        assert!(h.can_some("quality:ManageSources"));
        assert!(!h.can_every("quality:ManageSources", "source"));
        let all = held(json!([
            { "effect": "Allow", "actions": ["quality:View*"], "resources": ["*"] },
        ]));
        assert!(all.can_every("quality:ViewSources", "source"));
        assert!(Held {
            everything: true,
            statements: vec![]
        }
        .can("quality:EditRules", "catalog/c"));
        assert!(!Held::default().can_some("quality:EditRules"));
    }

    #[test]
    fn globs() {
        assert!(glob("*", ""));
        assert!(glob("quality:View*", "quality:ViewRules"));
        assert!(!glob("quality:View*", "quality:EditRules"));
        assert!(glob("a*b*c", "aXXbYYc"));
        assert!(!glob("exact", "exactly"));
    }
}
