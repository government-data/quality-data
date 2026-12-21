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

/// What a person holds, and through a service account's token (decision
/// 0114, point 4) the account's own statements as a ceiling.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Held {
    pub(crate) everything: bool,
    pub(crate) statements: Vec<Statement>,
    /// A service account's own statements: `None`, no ceiling (its owner's
    /// apply, or no service account); `Some([])`, nothing.
    pub(crate) ceiling: Option<Vec<Statement>>,
}

impl Held {
    /// From `/v1/iam/effective`'s answer; `None` if it is not one. A
    /// `ceiling` that is neither null nor a list of statements is not one.
    pub(crate) fn from_effective(v: &Value) -> Option<Self> {
        let ceiling = match v.get("ceiling") {
            None | Some(Value::Null) => None,
            Some(c) => Some(serde_json::from_value(c.clone()).ok()?),
        };
        Some(Self {
            everything: v.get("everything")?.as_bool()?,
            statements: serde_json::from_value(v.get("statements")?.clone()).ok()?,
            ceiling,
        })
    }

    /// The ceiling as statements a person could hold.
    fn ceiling(&self) -> Option<Held> {
        self.ceiling.as_ref().map(|c| Held {
            everything: false,
            statements: c.clone(),
            ceiling: None,
        })
    }

    /// Whether `action` on `resource` is allowed: by the statements, and
    /// by the ceiling when there is one.
    pub(crate) fn can(&self, action: &str, resource: &str) -> bool {
        self.allows(action, resource) && self.ceiling().is_none_or(|c| c.allows(action, resource))
    }

    /// Whether `action` on `resource` is allowed by the statements alone.
    fn allows(&self, action: &str, resource: &str) -> bool {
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

    /// Whether `action` is allowed on some resource: some resource an allow
    /// names is reached by no deny (an explicit deny wins), under the
    /// ceiling's too (each on its own: a route still checks the resource
    /// with [`Held::can`]).
    pub(crate) fn can_some(&self, action: &str) -> bool {
        self.some(action) && self.ceiling().is_none_or(|c| c.some(action))
    }

    fn some(&self, action: &str) -> bool {
        if self.everything {
            return true;
        }
        let fresh = self.fresh();
        let denies: Vec<&String> = self.resources(action, Effect::Deny).collect();
        // An allow's `*`s written as a character no pattern holds: if a
        // deny matches that name it matches every name the allow does.
        self.resources(action, Effect::Allow).any(|r| {
            let name = r.replace('*', &fresh.to_string());
            !denies.iter().any(|d| glob(d, &name))
        })
    }

    /// Whether `action` is allowed on every resource of `kind`, those to
    /// come included: allowed on all and denied on none of them (decision
    /// 0064). Any deny that may reach a resource of the kind (`*`,
    /// `<kind>/x`, `pipe*`, `*/prod`) refuses it.
    pub(crate) fn can_every(&self, action: &str, kind: &str) -> bool {
        self.every(action, kind) && self.ceiling().is_none_or(|c| c.every(action, kind))
    }

    fn every(&self, action: &str, kind: &str) -> bool {
        if self.everything {
            return true;
        }
        let prefix = format!("{kind}/");
        // An allow matching `<kind>/` and a character no pattern holds
        // matches every name of the kind.
        let any = format!("{prefix}{}", self.fresh());
        let all = self.resources(action, Effect::Allow).any(|r| glob(r, &any));
        all && !self
            .resources(action, Effect::Deny)
            .any(|r| may_start(r, &prefix))
    }

    /// The resource patterns of the statements of `effect` that speak of
    /// `action`.
    fn resources<'a>(
        &'a self,
        action: &'a str,
        effect: Effect,
    ) -> impl Iterator<Item = &'a String> {
        self.statements
            .iter()
            .filter(move |s| s.effect == effect && s.speaks_of(action))
            .flat_map(|s| s.resources.iter())
    }

    /// A character none of the statements' patterns holds.
    fn fresh(&self) -> char {
        let used = |c: char| {
            self.statements
                .iter()
                .flat_map(|s| s.actions.iter().chain(s.resources.iter()))
                .any(|p| p.contains(c))
        };
        ('\u{E000}'..='\u{F8FF}')
            .find(|c| !used(*c))
            .unwrap_or('\u{10FFFD}')
    }
}

/// Whether `pattern` matches some text that starts with `prefix`.
fn may_start(pattern: &str, prefix: &str) -> bool {
    let mut p = pattern.chars();
    for c in prefix.chars() {
        match p.next() {
            Some('*') => return true,
            Some(x) if x == c => {}
            _ => return false,
        }
    }
    true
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
            ..Held::default()
        }
        .can("quality:EditRules", "catalog/c"));
        assert!(!Held::default().can_some("quality:EditRules"));
    }

    #[test]
    fn a_service_account_s_ceiling_narrows_what_its_owner_holds() {
        let land = json!({ "effect": "Allow", "actions": ["quality:LandFiles"],
                           "resources": ["source/ventas"] });
        let of = |ceiling: Value| {
            Held::from_effective(&json!({ "everything": true, "statements": [],
                                          "ceiling": ceiling }))
            .unwrap()
        };
        // No ceiling of its own: the owner's (here everything).
        let none = of(Value::Null);
        assert!(none.can("quality:ManageSources", "source/ventas"));
        // A ceiling: only what it allows too.
        let narrow = of(json!([land]));
        assert!(narrow.can("quality:LandFiles", "source/ventas"));
        assert!(!narrow.can("quality:LandFiles", "source/otra"));
        assert!(!narrow.can("quality:ManageSources", "source/ventas"));
        assert!(narrow.can_some("quality:LandFiles") && !narrow.can_some("quality:EditRules"));
        // An empty ceiling: nothing.
        let empty = of(json!([]));
        assert!(!empty.can("quality:LandFiles", "source/ventas"));
        // The ceiling never widens the owner's.
        let owner = Held::from_effective(&json!({ "everything": false, "statements": [],
                                                  "ceiling": [land] }))
        .unwrap();
        assert!(!owner.can("quality:LandFiles", "source/ventas"));
        assert!(
            Held::from_effective(&json!({ "everything": true, "statements": [],
                                               "ceiling": "x" }))
            .is_none()
        );
    }

    #[test]
    fn globs() {
        assert!(glob("*", ""));
        assert!(glob("quality:View*", "quality:ViewRules"));
        assert!(!glob("quality:View*", "quality:EditRules"));
        assert!(glob("a*b*c", "aXXbYYc"));
        assert!(!glob("exact", "exactly"));
    }

    #[test]
    fn a_deny_that_may_reach_a_resource_of_the_kind_refuses_every() {
        let allow_all = json!({ "effect": "Allow", "actions": ["quality:*"], "resources": ["*"] });
        for deny in ["pipe*", "*/prod", "pipeline/pr*d", "p*e/x", "*e/*"] {
            let h = held(json!([
                allow_all,
                { "effect": "Deny", "actions": ["quality:ViewPersonalData"], "resources": [deny] },
            ]));
            assert!(
                !h.can_every("quality:ViewPersonalData", "pipeline"),
                "deny {deny} reaches some pipeline"
            );
        }
        for deny in ["source/*", "pipelines/*", "x*"] {
            let h = held(json!([
                allow_all,
                { "effect": "Deny", "actions": ["quality:ViewPersonalData"], "resources": [deny] },
            ]));
            assert!(
                h.can_every("quality:ViewPersonalData", "pipeline"),
                "deny {deny} reaches no pipeline"
            );
        }
        let narrow = held(json!([
            { "effect": "Allow", "actions": ["quality:*"], "resources": ["source/a"] },
            { "effect": "Deny", "actions": ["quality:*"], "resources": ["source/*"] },
        ]));
        assert!(
            !narrow.can_some("quality:ViewSources"),
            "denied wherever allowed"
        );
        // `*` as a resource is a name, not every resource: a deny of one
        // dataset does not reach it, so "every dataset" asks `can_every`.
        let one_denied = held(json!([
            allow_all,
            { "effect": "Deny", "actions": ["quality:ManageDatasets"], "resources": ["dataset/prod"] },
        ]));
        assert!(one_denied.can("quality:ManageDatasets", "dataset/*"));
        assert!(!one_denied.can_every("quality:ManageDatasets", "dataset"));
    }

    mod oracle {
        use super::*;
        use proptest::prelude::*;

        /// `pattern` matches `text`, by plain recursion.
        fn matches(p: &[char], t: &[char]) -> bool {
            match p.split_first() {
                None => t.is_empty(),
                Some(('*', rest)) => (0..=t.len()).any(|k| matches(rest, &t[k..])),
                Some((c, rest)) => t.first() == Some(c) && matches(rest, &t[1..]),
            }
        }
        fn m(p: &str, t: &str) -> bool {
            let (p, t): (Vec<char>, Vec<char>) = (p.chars().collect(), t.chars().collect());
            matches(&p, &t)
        }

        /// Every string of up to `len` characters of `a`, `b`, `/` and
        /// `x` (a character no pattern holds).
        fn strings(len: usize) -> Vec<String> {
            let mut out = vec![String::new()];
            let mut last = vec![String::new()];
            for _ in 0..len {
                last = last
                    .iter()
                    .flat_map(|s| ['a', 'b', '/', 'x'].map(|c| format!("{s}{c}")))
                    .collect();
                out.extend(last.iter().cloned());
            }
            out
        }

        fn can(st: &[Statement], action: &str, resource: &str) -> bool {
            let speaks = |s: &&Statement| s.actions.iter().any(|a| m(a, action));
            let hits = |s: &&Statement| s.resources.iter().any(|r| m(r, resource));
            let on = |e: Effect| st.iter().filter(speaks).filter(hits).any(|s| s.effect == e);
            on(Effect::Allow) && !on(Effect::Deny)
        }

        fn pattern() -> impl Strategy<Value = String> {
            proptest::collection::vec(
                prop_oneof![Just('a'), Just('b'), Just('/'), Just('*')],
                0..=5,
            )
            .prop_map(|c| c.into_iter().collect())
        }
        fn statement() -> impl Strategy<Value = Statement> {
            (
                any::<bool>(),
                prop_oneof![Just("q:A"), Just("q:B"), Just("q:*"), Just("*")],
                proptest::collection::vec(pattern(), 1..=2),
            )
                .prop_map(|(allow, action, resources)| Statement {
                    effect: if allow { Effect::Allow } else { Effect::Deny },
                    actions: vec![action.to_string()],
                    resources,
                })
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(400))]

            #[test]
            fn glob_is_the_plain_match(p in pattern(), t in "[ab/x]{0,6}") {
                prop_assert_eq!(glob(&p, &t), m(&p, &t));
            }

            #[test]
            fn the_checks_agree_with_brute_force(
                st in proptest::collection::vec(statement(), 0..=3),
            ) {
                let h = Held { everything: false, statements: st.clone(), ceiling: None };
                let all = strings(6);
                for r in &all {
                    prop_assert_eq!(h.can("q:A", r), can(&st, "q:A", r), "can on {}", r);
                }
                let some = all.iter().any(|r| can(&st, "q:A", r));
                prop_assert_eq!(h.can_some("q:A"), some, "can_some");
                let every = all.iter().all(|s| can(&st, "q:A", &format!("a/{s}")));
                prop_assert_eq!(h.can_every("q:A", "a"), every, "can_every");
            }
        }
    }
}
