//! A column's name as the classes read it: folded (lowercase letters and
//! digits, accents gone) and cut into its parts (`FecUltActualiza` →
//! `fec`, `ult`, `actualiza`; `Nombre_Contraparte` → `nombre`,
//! `contraparte`).

/// `name` lowercase, accents folded, only letters and digits.
pub fn fold(name: &str) -> String {
    name.chars()
        .filter_map(|c| {
            let c = fold_char(c);
            c.is_ascii_alphanumeric().then(|| c.to_ascii_lowercase())
        })
        .collect()
}

fn fold_char(c: char) -> char {
    match c {
        'á' | 'Á' | 'à' | 'À' => 'a',
        'é' | 'É' | 'è' | 'È' => 'e',
        'í' | 'Í' => 'i',
        'ó' | 'Ó' | 'ò' | 'Ò' => 'o',
        'ú' | 'Ú' | 'ü' | 'Ü' => 'u',
        'ñ' | 'Ñ' => 'n',
        c => c,
    }
}

/// A name, folded whole and in parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnName {
    pub folded: String,
    pub parts: Vec<String>,
}

impl ColumnName {
    pub fn new(name: &str) -> Self {
        Self {
            folded: fold(name),
            parts: parts(name),
        }
    }

    /// Whether the folded name holds any of `words` anywhere.
    pub fn contains_any(&self, words: &[&str]) -> bool {
        words.iter().any(|w| self.folded.contains(w))
    }

    /// Whether one of its parts is exactly one of `words`.
    pub fn has_part(&self, words: &[&str]) -> bool {
        self.parts.iter().any(|p| words.contains(&p.as_str()))
    }

    /// Whether its first part is one of `words`.
    pub fn starts_with_part(&self, words: &[&str]) -> bool {
        self.parts
            .first()
            .is_some_and(|p| words.contains(&p.as_str()))
    }

    /// Whether the whole name is one of `words`.
    pub fn is(&self, words: &[&str]) -> bool {
        words.contains(&self.folded.as_str())
    }
}

/// The parts of a name: split at anything not a letter or digit, at a
/// lowercase-to-uppercase step and before the last capital of a run
/// followed by lowercase (`NITCliente` → `nit`, `cliente`); digits stand
/// apart.
fn parts(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().map(fold_char).collect();
    let mut parts = Vec::new();
    let mut current = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_ascii_alphanumeric() {
            push(&mut parts, &mut current);
            continue;
        }
        let prev = i.checked_sub(1).map(|j| chars[j]);
        let next = chars.get(i + 1).copied();
        let step = prev.is_some_and(|p| {
            (p.is_ascii_lowercase() && c.is_ascii_uppercase())
                || (p.is_ascii_digit() != c.is_ascii_digit() && p.is_ascii_alphanumeric())
                || (p.is_ascii_uppercase()
                    && c.is_ascii_uppercase()
                    && next.is_some_and(|n| n.is_ascii_lowercase()))
        });
        if step {
            push(&mut parts, &mut current);
        }
        current.push(c.to_ascii_lowercase());
    }
    push(&mut parts, &mut current);
    parts
}

fn push(parts: &mut Vec<String>, current: &mut String) {
    if !current.is_empty() {
        parts.push(std::mem::take(current));
    }
}

/// A field's name from its column's: the column's own when it is a name
/// (decision 0044: a field is named as its column), or else made one
/// (`client id` → `ClientId`).
pub fn field_name(column: &str) -> String {
    let named = column
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && column
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_');
    if named {
        return column.to_string();
    }
    let name: String = column
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut chars = p.chars();
            chars.next().map_or(String::new(), |f| {
                f.to_ascii_uppercase().to_string() + chars.as_str()
            })
        })
        .collect();
    match name.chars().next() {
        Some(c) if c.is_ascii_alphabetic() => name,
        _ => format!("F{name}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_fold_and_split_into_parts() {
        assert_eq!(fold("FechaÚltimaActualización"), "fechaultimaactualizacion");
        let p = |n: &str| ColumnName::new(n).parts;
        assert_eq!(p("FecUltActualiza"), ["fec", "ult", "actualiza"]);
        assert_eq!(p("Nombre_Contraparte"), ["nombre", "contraparte"]);
        assert_eq!(p("NombreTX"), ["nombre", "tx"]);
        assert_eq!(p("FamNit1"), ["fam", "nit", "1"]);
        assert_eq!(p("NITCliente"), ["nit", "cliente"]);
        assert_eq!(p("OFICINA"), ["oficina"]);
        assert_eq!(p("tipo_cliente_2"), ["tipo", "cliente", "2"]);
    }

    #[test]
    fn a_field_is_named_as_its_column_or_made_one() {
        assert_eq!(field_name("Nit"), "Nit");
        assert_eq!(field_name("client id"), "ClientId");
        assert_eq!(field_name("1st"), "F1st");
    }
}
