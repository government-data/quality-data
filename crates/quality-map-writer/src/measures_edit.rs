//! The `measures:` section of a dataset's global rules edited in place,
//! subsection by subsection, in the shape `sfc_matrix.py` writes
//! (decision 0111): wrapped flow lists (`completeness`, `timeliness.fields`),
//! one line per field (`validity: { Field: kind }`, `uniqueness: { Field:
//! {} }`), flow items (`accuracy: - { income, expenses }`). Lines outside
//! what changes, comments included, stay as written.

use std::ops::Range;

use crate::text::{
    child_indent, entry, find_key, idle, indent, join, key_of, lines, spanned_list, unquoted,
    value_of, wrapped_list,
};

/// The width wrapped lists keep under.
const WIDTH: usize = 88;

/// The global rules' text, being edited.
#[derive(Debug, Clone)]
pub(crate) struct MeasuresText {
    lines: Vec<String>,
}

impl MeasuresText {
    pub(crate) fn new(text: &str) -> Self {
        let mut m = Self { lines: lines(text) };
        m.open();
        m
    }

    pub(crate) fn text(&self) -> String {
        join(&self.lines)
    }

    /// `measures:` as a block: `measures: {}` opened, a missing one added
    /// before `references:` (or at the end).
    fn open(&mut self) {
        match self.top() {
            Some(i) if value_of(&self.lines[i]) == "{}" => self.lines[i] = "measures:".into(),
            Some(_) => {}
            None => {
                let at = (0..self.lines.len())
                    .find(|&i| {
                        indent(&self.lines[i]) == 0 && key_of(&self.lines[i]) == Some("references")
                    })
                    .unwrap_or(self.lines.len());
                self.lines.insert(at, "measures:".into());
            }
        }
    }

    fn top(&self) -> Option<usize> {
        (0..self.lines.len())
            .find(|&i| indent(&self.lines[i]) == 0 && key_of(&self.lines[i]) == Some("measures"))
    }

    fn block(&self) -> Range<usize> {
        let at = self.top().expect("opened");
        entry(&self.lines, at)
    }

    fn sub_indent(&self) -> usize {
        child_indent(&self.lines, &self.block(), 2)
    }

    /// The line of subsection `name`, added (`name: {}`/`[]`) if missing.
    fn sub(&mut self, name: &str, empty: &str) -> usize {
        let block = self.block();
        let at = self.sub_indent();
        if let Some(i) = find_key(&self.lines, block.start + 1..block.end, at, name) {
            return i;
        }
        self.lines
            .insert(block.end, format!("{}{name}: {empty}", " ".repeat(at)));
        block.end
    }

    /// Edits the flow list of `key` at line `at` (the line of the key).
    fn edit_list(&mut self, at: usize, edit: impl FnOnce(&mut Vec<String>)) -> bool {
        let Some((mut items, span)) = spanned_list(&self.lines, at) else {
            return false;
        };
        let before = items.clone();
        edit(&mut items);
        if items != before {
            let key = key_of(&self.lines[at]).unwrap_or_default().to_string();
            let new = wrapped_list(indent(&self.lines[at]), &key, &items, WIDTH);
            self.lines.splice(span, new);
        }
        true
    }

    /// Edits the map under the line `at`: `field` set to `value`, or removed.
    fn edit_map(&mut self, at: usize, field: &str, value: Option<&str>) {
        if value_of(&self.lines[at]) == "{}" {
            let key = key_of(&self.lines[at]).unwrap_or_default().to_string();
            self.lines[at] = format!("{}{key}:", " ".repeat(indent(&self.lines[at])));
        }
        let range = entry(&self.lines, at);
        let child = child_indent(&self.lines, &range, indent(&self.lines[at]) + 2);
        let line = value.map(|v| format!("{}{field}: {v}", " ".repeat(child)));
        match (
            find_key(&self.lines, range.start + 1..range.end, child, field),
            line,
        ) {
            (Some(i), Some(l)) => {
                let old = entry(&self.lines, i);
                self.lines.splice(old, [l]);
            }
            (Some(i), None) => {
                let old = entry(&self.lines, i);
                self.lines.drain(old);
            }
            (None, Some(l)) => self.lines.insert(range.end, l),
            (None, None) => {}
        }
        let range = entry(&self.lines, at);
        if range.len() == 1
            || self.lines[range.start + 1..range.end]
                .iter()
                .all(|l| idle(l))
        {
            let key = key_of(&self.lines[at]).unwrap_or_default().to_string();
            self.lines[at] = format!("{}{key}: {{}}", " ".repeat(indent(&self.lines[at])));
        }
    }

    /// `field` in (or out of) a list subsection: `completeness`, or
    /// `timeliness.fields`. A scoped map (`Field: { population }`) takes
    /// `Field: {}`.
    pub(crate) fn listed(&mut self, path: &[&str], field: &str, on: bool) {
        let at = self.path_line(path, "[]");
        let edited = self.edit_list(at, |items| {
            let there = items.iter().any(|i| i == field);
            if on && !there {
                items.push(field.to_string());
            } else if !on {
                items.retain(|i| i != field);
            }
        });
        if !edited {
            self.edit_map(at, field, on.then_some("{}"));
        }
    }

    /// The line of `path` (`["timeliness", "fields"]`), made if missing.
    fn path_line(&mut self, path: &[&str], empty: &str) -> usize {
        let [first, rest @ ..] = path else {
            unreachable!("a path has a subsection")
        };
        if rest.is_empty() {
            return self.sub(first, empty);
        }
        let at = self.sub(first, "{}");
        if value_of(&self.lines[at]) == "{}" {
            let key = key_of(&self.lines[at]).unwrap_or_default().to_string();
            self.lines[at] = format!("{}{key}:", " ".repeat(indent(&self.lines[at])));
        }
        let range = entry(&self.lines, at);
        let child = child_indent(&self.lines, &range, indent(&self.lines[at]) + 2);
        match find_key(&self.lines, range.start + 1..range.end, child, rest[0]) {
            Some(i) => i,
            None => {
                self.lines.insert(
                    range.end,
                    format!("{}{}: {empty}", " ".repeat(child), rest[0]),
                );
                range.end
            }
        }
    }

    /// `field`'s line in a map subsection (`validity`, `uniqueness`,
    /// `consistency`): set to `value`, or removed.
    pub(crate) fn mapped(&mut self, sub: &str, field: &str, value: Option<&str>) {
        let at = self.sub(sub, "{}");
        self.edit_map(at, field, value);
    }

    /// A key of `timeliness` (`date`, `default_days`) set.
    pub(crate) fn timeliness_value(&mut self, key: &str, value: &str) {
        let at = self.path_line(&["timeliness", key], value);
        let pad = " ".repeat(indent(&self.lines[at]));
        self.lines[at] = format!("{pad}{key}: {value}");
    }

    /// An accuracy pair appended, unless one names the same two fields.
    pub(crate) fn add_pair(&mut self, income: &str, expenses: &str) {
        let at = self.sub("accuracy", "[]");
        if value_of(&self.lines[at]) == "[]" {
            let key_indent = indent(&self.lines[at]);
            self.lines[at] = format!("{}accuracy:", " ".repeat(key_indent));
        }
        let range = entry(&self.lines, at);
        let item = format!("{{ income: {income}, expenses: {expenses} }}");
        if self.lines[range.clone()].iter().any(|l| l.contains(&item)) {
            return;
        }
        let child = child_indent(&self.lines, &range, indent(&self.lines[at]) + 2);
        self.lines
            .insert(range.end, format!("{}- {item}", " ".repeat(child)));
    }

    /// Every accuracy pair naming `field` removed.
    pub(crate) fn drop_pairs_of(&mut self, field: &str) {
        let block = self.block();
        let at = self.sub_indent();
        let Some(acc) = find_key(&self.lines, block.start + 1..block.end, at, "accuracy") else {
            return;
        };
        let range = entry(&self.lines, acc);
        let names = |l: &str| {
            l.split([',', '{', '}'])
                .filter_map(|p| p.split_once(':'))
                .any(|(_, v)| unquoted(v) == field)
        };
        let keep: Vec<String> = self.lines[range.start + 1..range.end]
            .iter()
            .filter(|l| !(l.trim_start().starts_with('-') && names(l)))
            .cloned()
            .collect();
        let empty = keep.iter().all(|l| idle(l));
        let head = if empty {
            format!("{}accuracy: []", " ".repeat(indent(&self.lines[acc])))
        } else {
            self.lines[acc].clone()
        };
        self.lines.splice(
            range,
            std::iter::once(head).chain(keep.into_iter().filter(|_| !empty)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skeleton_gets_its_cells_and_a_matrix_keeps_its_shape() {
        let mut m = MeasuresText::new(&crate::skeleton::global_skeleton("d"));
        m.listed(&["completeness"], "Nit", true);
        m.listed(&["completeness"], "Email", true);
        m.mapped("validity", "Nit", Some("document"));
        m.mapped("uniqueness", "Nit", Some("{}"));
        m.add_pair("TotIngresos", "TotEgresos");
        m.listed(&["timeliness", "fields"], "Email", true);
        m.timeliness_value("date", "FecUltActualiza");
        m.timeliness_value("default_days", "0");
        let text = m.text();
        let file = quality_rules_model::parse(&text).expect(&text);
        let measures = file.measures.unwrap().value;
        assert_eq!(measures.validity.len(), 1);
        assert_eq!(measures.uniqueness.len(), 1);
        assert_eq!(measures.accuracy.len(), 1);
        assert!(text.contains("  completeness: [Nit, Email]\n"));
        assert!(text.contains(
            "  timeliness:\n    fields: [Email]\n    date: FecUltActualiza\n    default_days: 0\n"
        ));
        let mut m = MeasuresText::new(&text);
        m.listed(&["completeness"], "Nit", false);
        m.mapped("validity", "Nit", None);
        m.drop_pairs_of("TotEgresos");
        let text = m.text();
        quality_rules_model::parse(&text).expect(&text);
        assert!(text.contains("  completeness: [Email]\n  validity: {}\n"));
        assert!(text.contains("  accuracy: []\n"));
    }
}
