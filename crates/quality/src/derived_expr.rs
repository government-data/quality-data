//! A mapping's derived field (decision 0114, amendment of 2026-12-27,
//! ruling 7): a restricted expression over the row's mapped fields,
//! written to silver at derive time. No code runs: the expression is
//! parsed into a closed set of operators and functions and written as
//! Trino SQL over the typed fields. Pure.
//!
//! ```text
//! expr    := compare
//! compare := concat (("=" | "<>" | "<" | "<=" | ">" | ">=") concat)?
//! concat  := sum ("||" sum)*
//! sum     := product (("+" | "-") product)*
//! product := unary (("*" | "/") unary)*
//! unary   := "-" unary | atom
//! atom    := number | 'text' | Field | function "(" expr ("," expr)* ")" | "(" expr ")"
//! ```
//!
//! Functions, by their SQL (Trino) names: `upper`, `lower`, `trim`,
//! `length`, `substring(t, start[, n])` (also `substr`), `concat(a, b…)`,
//! `coalesce(a, b…)`, `nullif(a, b)`, `round(n[, d])`, `abs`, `year`,
//! `month`, `day`, `date_diff('day' | 'month' | 'year', a, b)`,
//! `if(c, a, b)`, and `cast(a AS varchar | bigint | double | date | boolean)`.
//! A field is a mapped field's name (letters, digits, `_`).

use std::collections::BTreeSet;

/// The longest expression taken, in characters.
pub const MAX_CHARS: usize = 2000;

/// How deep an expression may nest.
const MAX_DEPTH: usize = 32;

/// Why an expression is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprError {
    /// Not of the grammar (or too long, or too deep), at this character.
    Syntax(usize),
    /// A name that is no mapped field.
    UnknownField(String),
    /// A function not in the list, or with another number of arguments.
    Function(String),
}

impl ExprError {
    /// Its code, as the mapping's checks and the form say it.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Syntax(_) => "derived_syntax",
            Self::UnknownField(_) => "derived_unknown_field",
            Self::Function(_) => "derived_function",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(String),
    Text(String),
    Name(String),
    Op(&'static str),
    Open,
    Close,
    Comma,
}

const OPS: [&str; 11] = ["||", "<=", ">=", "<>", "=", "<", ">", "+", "-", "*", "/"];

fn lex(s: &str) -> Result<Vec<(usize, Tok)>, ExprError> {
    let cs: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() {
            let start = i;
            while i < cs.len() && (cs[i].is_ascii_digit() || cs[i] == '.') {
                i += 1;
            }
            let n: String = cs[start..i].iter().collect();
            if n.matches('.').count() > 1 || n.ends_with('.') {
                return Err(ExprError::Syntax(start));
            }
            out.push((start, Tok::Num(n)));
        } else if c == '\'' {
            let start = i;
            i += 1;
            let mut t = String::new();
            loop {
                match cs.get(i) {
                    None => return Err(ExprError::Syntax(start)),
                    Some('\'') if cs.get(i + 1) == Some(&'\'') => {
                        t.push('\'');
                        i += 2;
                    }
                    Some('\'') => {
                        i += 1;
                        break;
                    }
                    Some(&ch) if ch.is_control() => return Err(ExprError::Syntax(i)),
                    Some(&ch) => {
                        t.push(ch);
                        i += 1;
                    }
                }
            }
            out.push((start, Tok::Text(t)));
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < cs.len() && (cs[i].is_alphanumeric() || cs[i] == '_') {
                i += 1;
            }
            out.push((start, Tok::Name(cs[start..i].iter().collect())));
        } else if c == '(' {
            out.push((i, Tok::Open));
            i += 1;
        } else if c == ')' {
            out.push((i, Tok::Close));
            i += 1;
        } else if c == ',' {
            out.push((i, Tok::Comma));
            i += 1;
        } else {
            let rest: String = cs[i..cs.len().min(i + 2)].iter().collect();
            let op = OPS
                .iter()
                .find(|o| rest.starts_with(**o))
                .ok_or(ExprError::Syntax(i))?;
            out.push((i, Tok::Op(op)));
            i += op.chars().count();
        }
    }
    Ok(out)
}

/// The functions: name, least and most arguments (`usize::MAX`: any).
/// The functions an expression may call, with their least and most
/// arguments.
pub const FUNCTIONS: [(&str, usize, usize); 16] = [
    ("upper", 1, 1),
    ("lower", 1, 1),
    ("trim", 1, 1),
    ("length", 1, 1),
    ("substring", 2, 3),
    ("substr", 2, 3),
    ("concat", 2, 16),
    ("coalesce", 2, 16),
    ("nullif", 2, 2),
    ("round", 1, 2),
    ("abs", 1, 1),
    ("year", 1, 1),
    ("month", 1, 1),
    ("day", 1, 1),
    ("date_diff", 3, 3),
    ("if", 3, 3),
];

struct Parser<'a> {
    toks: Vec<(usize, Tok)>,
    at: usize,
    field: &'a dyn Fn(&str) -> Option<String>,
    used: BTreeSet<String>,
    depth: usize,
    end: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at).map(|(_, t)| t)
    }

    fn here(&self) -> usize {
        self.toks.get(self.at).map_or(self.end, |(p, _)| *p)
    }

    fn op(&mut self, ops: &[&str]) -> Option<&'static str> {
        match self.peek() {
            Some(Tok::Op(o)) if ops.contains(o) => {
                let o = *o;
                self.at += 1;
                Some(o)
            }
            _ => None,
        }
    }

    fn deeper(&mut self) -> Result<(), ExprError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(ExprError::Syntax(self.here()));
        }
        Ok(())
    }

    fn expr(&mut self) -> Result<String, ExprError> {
        self.deeper()?;
        let left = self.concat()?;
        let out = match self.op(&["=", "<>", "<", "<=", ">", ">="]) {
            Some(o) => format!("({left} {o} {})", self.concat()?),
            None => left,
        };
        self.depth -= 1;
        Ok(out)
    }

    fn concat(&mut self) -> Result<String, ExprError> {
        let mut parts = vec![self.sum()?];
        while self.op(&["||"]).is_some() {
            parts.push(self.sum()?);
        }
        Ok(if parts.len() == 1 {
            parts.remove(0)
        } else {
            let cast: Vec<String> = parts
                .iter()
                .map(|p| format!("CAST({p} AS VARCHAR)"))
                .collect();
            format!("concat({})", cast.join(", "))
        })
    }

    fn sum(&mut self) -> Result<String, ExprError> {
        let mut out = self.product()?;
        while let Some(o) = self.op(&["+", "-"]) {
            out = format!("({out} {o} {})", self.product()?);
        }
        Ok(out)
    }

    fn product(&mut self) -> Result<String, ExprError> {
        let mut out = self.unary()?;
        while let Some(o) = self.op(&["*", "/"]) {
            let right = self.unary()?;
            // A division by zero is no value (the row's field not derived).
            out = if o == "/" {
                format!("(CAST({out} AS DOUBLE) / NULLIF(CAST({right} AS DOUBLE), 0))")
            } else {
                format!("({out} * {right})")
            };
        }
        Ok(out)
    }

    fn unary(&mut self) -> Result<String, ExprError> {
        if self.op(&["-"]).is_some() {
            self.deeper()?;
            let v = self.unary()?;
            self.depth -= 1;
            return Ok(format!("(-{v})"));
        }
        self.atom()
    }

    fn args(&mut self) -> Result<Vec<String>, ExprError> {
        let mut out = vec![self.expr()?];
        while self.peek() == Some(&Tok::Comma) {
            self.at += 1;
            out.push(self.expr()?);
        }
        if self.peek() != Some(&Tok::Close) {
            return Err(ExprError::Syntax(self.here()));
        }
        self.at += 1;
        Ok(out)
    }

    fn atom(&mut self) -> Result<String, ExprError> {
        let here = self.here();
        let Some((_, tok)) = self.toks.get(self.at).cloned() else {
            return Err(ExprError::Syntax(here));
        };
        self.at += 1;
        match tok {
            Tok::Num(n) => Ok(n),
            Tok::Text(t) => Ok(format!("'{}'", t.replace('\'', "''"))),
            Tok::Open => {
                let v = self.expr()?;
                if self.peek() != Some(&Tok::Close) {
                    return Err(ExprError::Syntax(self.here()));
                }
                self.at += 1;
                Ok(format!("({v})"))
            }
            Tok::Name(n) if self.peek() == Some(&Tok::Open) => {
                self.at += 1;
                let lower = n.to_lowercase();
                if lower == "cast" {
                    return self.cast();
                }
                let (_, least, most) = FUNCTIONS
                    .iter()
                    .find(|(f, _, _)| *f == lower)
                    .ok_or_else(|| ExprError::Function(n.clone()))?;
                let a = self.args()?;
                if a.len() < *least || a.len() > *most {
                    return Err(ExprError::Function(n));
                }
                if lower == "date_diff" && !DATE_UNITS.contains(&a[0].as_str()) {
                    return Err(ExprError::Function(n));
                }
                Ok(function(&lower, &a))
            }
            Tok::Name(n) => {
                let sql = (self.field)(&n).ok_or_else(|| ExprError::UnknownField(n.clone()))?;
                self.used.insert(n);
                Ok(sql)
            }
            _ => Err(ExprError::Syntax(here)),
        }
    }
}

/// `date_diff`'s units, as SQL texts.
const DATE_UNITS: [&str; 3] = ["'day'", "'month'", "'year'"];

/// `cast`'s types.
const CAST_TYPES: [&str; 5] = ["varchar", "bigint", "double", "date", "boolean"];

impl Parser<'_> {
    /// `cast(a AS type)`, after `cast(`.
    fn cast(&mut self) -> Result<String, ExprError> {
        let v = self.expr()?;
        let word = |p: &Self, i: usize| match p.toks.get(i) {
            Some((_, Tok::Name(n))) => Some(n.to_lowercase()),
            _ => None,
        };
        if word(self, self.at).as_deref() != Some("as") {
            return Err(ExprError::Syntax(self.here()));
        }
        self.at += 1;
        let ty = word(self, self.at)
            .filter(|t| CAST_TYPES.contains(&t.as_str()))
            .ok_or_else(|| ExprError::Function("cast".into()))?;
        self.at += 1;
        if self.peek() != Some(&Tok::Close) {
            return Err(ExprError::Syntax(self.here()));
        }
        self.at += 1;
        Ok(format!("CAST({v} AS {})", ty.to_uppercase()))
    }
}

fn function(name: &str, a: &[String]) -> String {
    let text = |v: &str| format!("CAST({v} AS VARCHAR)");
    match name {
        "upper" | "lower" | "trim" | "length" => format!("{name}({})", text(&a[0])),
        "substr" | "substring" => format!(
            "substr({}, {})",
            text(&a[0]),
            a[1..]
                .iter()
                .map(|v| format!("CAST({v} AS BIGINT)"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        "concat" => format!(
            "concat({})",
            a.iter().map(|v| text(v)).collect::<Vec<_>>().join(", ")
        ),
        "round" if a.len() == 2 => format!("round({}, CAST({} AS INTEGER))", a[0], a[1]),
        "year" | "month" | "day" => format!("{name}(CAST({} AS DATE))", a[0]),
        "date_diff" => format!(
            "date_diff({}, CAST({} AS DATE), CAST({} AS DATE))",
            a[0], a[1], a[2]
        ),
        "if" => format!("(CASE WHEN {} THEN {} ELSE {} END)", a[0], a[1], a[2]),
        _ => format!("{name}({})", a.join(", ")),
    }
}

/// An expression parsed: its Trino SQL and the fields it reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub sql: String,
    pub fields: BTreeSet<String>,
}

/// `expr` as Trino SQL, each field written by `field` (none: not a field).
pub fn parse(expr: &str, field: &dyn Fn(&str) -> Option<String>) -> Result<Parsed, ExprError> {
    if expr.chars().count() > MAX_CHARS || expr.trim().is_empty() {
        return Err(ExprError::Syntax(0));
    }
    let toks = lex(expr)?;
    let mut p = Parser {
        toks,
        at: 0,
        field,
        used: BTreeSet::new(),
        depth: 0,
        end: expr.chars().count(),
    };
    let sql = p.expr()?;
    if p.at != p.toks.len() {
        return Err(ExprError::Syntax(p.here()));
    }
    Ok(Parsed {
        sql,
        fields: p.used,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn fields(n: &str) -> Option<String> {
        ["Saldo", "Tasa", "Nombre", "Apellido", "Fecha"]
            .contains(&n)
            .then(|| format!("s.\"{n}\""))
    }

    #[test]
    fn expressions_by_example() {
        let p = parse("Saldo * Tasa / 100", &fields).unwrap();
        assert_eq!(
            p.sql,
            "(CAST((s.\"Saldo\" * s.\"Tasa\") AS DOUBLE) / NULLIF(CAST(100 AS DOUBLE), 0))"
        );
        assert_eq!(p.fields.len(), 2);
        let p = parse("upper(trim(Nombre)) || ' ' || Apellido", &fields).unwrap();
        assert!(p.sql.starts_with("concat(CAST(upper(CAST(trim("));
        assert!(parse("if(Saldo > 0, 'activo', 'sin saldo')", &fields).is_ok());
        assert_eq!(
            parse("date_diff('day', Fecha, Fecha)", &fields)
                .unwrap()
                .sql,
            "date_diff('day', CAST(s.\"Fecha\" AS DATE), CAST(s.\"Fecha\" AS DATE))"
        );
        assert_eq!(
            parse("date_diff('week', Fecha, Fecha)", &fields),
            Err(ExprError::Function("date_diff".into()))
        );
        assert_eq!(
            parse("cast(Saldo as varchar)", &fields).unwrap().sql,
            "CAST(s.\"Saldo\" AS VARCHAR)"
        );
        assert_eq!(
            parse("CAST(Saldo AS json)", &fields),
            Err(ExprError::Function("cast".into()))
        );
        assert!(matches!(
            parse("cast(Saldo)", &fields),
            Err(ExprError::Syntax(_))
        ));
        assert!(parse("substring(Nombre, 1, 3)", &fields).is_ok());
        assert_eq!(
            parse("Otro + 1", &fields),
            Err(ExprError::UnknownField("Otro".into()))
        );
        assert_eq!(
            parse("system(1)", &fields),
            Err(ExprError::Function("system".into()))
        );
        assert!(matches!(
            parse("Saldo +", &fields),
            Err(ExprError::Syntax(_))
        ));
        assert!(matches!(
            parse("'a'; DROP", &fields),
            Err(ExprError::Syntax(_))
        ));
        assert_eq!(parse("'O''Brien'", &fields).unwrap().sql, "'O''Brien'");
    }

    proptest! {
        /// Any text is parsed or refused, never a panic; what parses
        /// names only known fields and holds no statement separator or
        /// comment outside a quoted text.
        #[test]
        fn any_text_is_parsed_or_refused(s in "[ -~ñá]{0,80}") {
            if let Ok(p) = parse(&s, &fields) {
                prop_assert!(p.fields.iter().all(|f| fields(f).is_some()));
                let outside: String = p.sql.split('\'').step_by(2).collect();
                prop_assert!(!outside.contains(';') && !outside.contains("--"));
            }
        }

        /// Expressions built from the grammar parse.
        #[test]
        fn built_expressions_parse(
            a in prop::sample::select(vec!["Saldo", "Tasa", "1", "2.5", "'x'"]),
            b in prop::sample::select(vec!["Saldo", "Tasa", "3"]),
            op in prop::sample::select(vec!["+", "-", "*", "/", "||", "=", ">="]),
            f in prop::sample::select(vec!["abs", "round", "upper", "trim"]),
        ) {
            let e = format!("{f}({a} {op} ({b}))");
            prop_assert!(parse(&e, &fields).is_ok(), "{}", e);
        }
    }
}
