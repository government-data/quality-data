//! A dataset's mapping edited as text: a field added at the end of
//! `fields:`, a field's key set or removed (in its flow line, or as a line
//! of its block), a field removed, a top-level key (`key`, `dashboard`)
//! set or removed. Everything else stays as written.

use crate::flow;
use crate::text::{child_indent, entry, find_key, idle, indent, join, key_of, lines, value_of};

/// Something in the mapping the writer could not find or edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MappingEditError {
    NoFields,
    NoField(String),
    FieldTaken(String),
}

/// The mapping's text, being edited.
#[derive(Debug, Clone)]
pub(crate) struct MappingText {
    lines: Vec<String>,
}

impl MappingText {
    pub(crate) fn new(text: &str) -> Self {
        Self { lines: lines(text) }
    }

    pub(crate) fn text(&self) -> String {
        join(&self.lines)
    }

    /// The `fields:` line and its block.
    fn fields(&self) -> Result<(usize, std::ops::Range<usize>), MappingEditError> {
        let at = (0..self.lines.len())
            .find(|&i| indent(&self.lines[i]) == 0 && key_of(&self.lines[i]) == Some("fields"))
            .ok_or(MappingEditError::NoFields)?;
        Ok((at, entry(&self.lines, at)))
    }

    /// The indentation of the fields' entries.
    fn field_indent(&self) -> Result<usize, MappingEditError> {
        let (_, block) = self.fields()?;
        Ok(child_indent(&self.lines, &block, 2))
    }

    /// The lines of `field`'s entry.
    fn field(&self, field: &str) -> Result<std::ops::Range<usize>, MappingEditError> {
        let (_, block) = self.fields()?;
        let at = self.field_indent()?;
        let line = find_key(&self.lines, block, at, field)
            .ok_or_else(|| MappingEditError::NoField(field.to_string()))?;
        Ok(entry(&self.lines, line))
    }

    pub(crate) fn has_field(&self, field: &str) -> bool {
        self.field(field).is_ok()
    }

    /// Adds `field` as one flow line `{ … }` at the end of `fields:`.
    pub(crate) fn add_field(
        &mut self,
        field: &str,
        pairs: &[(String, String)],
    ) -> Result<(), MappingEditError> {
        if self.has_field(field) {
            return Err(MappingEditError::FieldTaken(field.to_string()));
        }
        let (_, block) = self.fields()?;
        let at = self.field_indent()?;
        let line = format!("{}{field}: {}", " ".repeat(at), flow::render(pairs));
        self.lines.insert(block.end, line);
        Ok(())
    }

    /// Removes `field`'s entry.
    pub(crate) fn remove_field(&mut self, field: &str) -> Result<(), MappingEditError> {
        let range = self.field(field)?;
        self.lines.drain(range);
        Ok(())
    }

    /// The value text of `key` in `field`'s entry, if written.
    pub(crate) fn field_value(&self, field: &str, key: &str) -> Option<String> {
        let range = self.field(field).ok()?;
        let head = &self.lines[range.start];
        if let Some(pairs) = flow::pairs(value_of(head)) {
            return pairs.into_iter().find(|(k, _)| k == key).map(|(_, v)| v);
        }
        let at = child_indent(&self.lines, &range, indent(head) + 2);
        let line = find_key(&self.lines, range.start + 1..range.end, at, key)?;
        let value = value_of(&self.lines[line]).to_string();
        if !value.is_empty() {
            return Some(value);
        }
        // A block list under the key (`roles:` then `- a`).
        let items: Vec<String> = self.lines[entry(&self.lines, line)]
            .iter()
            .skip(1)
            .filter(|l| !idle(l))
            .filter_map(|l| l.trim().strip_prefix('-').map(|v| v.trim().to_string()))
            .collect();
        Some(format!("[{}]", items.join(", ")))
    }

    /// Sets (or removes, `None`) `key` in `field`'s entry: in its flow
    /// line, or as one line of its block (replacing the key's lines).
    pub(crate) fn set_field_value(
        &mut self,
        field: &str,
        key: &str,
        value: Option<&str>,
    ) -> Result<(), MappingEditError> {
        let range = self.field(field)?;
        let head = self.lines[range.start].clone();
        if let Some(mut pairs) = flow::pairs(value_of(&head)) {
            flow::set(&mut pairs, key, value);
            let name_end = head.find(':').unwrap_or(head.len());
            self.lines[range.start] = format!("{}: {}", &head[..name_end], flow::render(&pairs));
            return Ok(());
        }
        let at = child_indent(&self.lines, &range, indent(&head) + 2);
        let line = format!("{}{key}: {}", " ".repeat(at), value.unwrap_or_default());
        match find_key(&self.lines, range.start + 1..range.end, at, key) {
            Some(i) => {
                let old = entry(&self.lines, i);
                match value {
                    Some(_) => {
                        self.lines.splice(old, [line]);
                    }
                    None => {
                        self.lines.drain(old);
                    }
                }
            }
            None if value.is_some() => self.lines.insert(range.end, line),
            None => {}
        }
        Ok(())
    }

    /// Sets (or removes) a top-level key: replaced where it is, else
    /// added before `fields:`.
    pub(crate) fn set_top(
        &mut self,
        key: &str,
        value: Option<&str>,
    ) -> Result<(), MappingEditError> {
        let at = (0..self.lines.len())
            .find(|&i| indent(&self.lines[i]) == 0 && key_of(&self.lines[i]) == Some(key));
        let line = value.map(|v| format!("{key}: {v}"));
        match (at, line) {
            (Some(i), Some(l)) => {
                let old = entry(&self.lines, i);
                self.lines.splice(old, [l]);
            }
            (Some(i), None) => {
                let old = entry(&self.lines, i);
                self.lines.drain(old);
            }
            (None, Some(l)) => {
                let (fields, _) = self.fields()?;
                self.lines.insert(fields, l);
            }
            (None, None) => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: &str = "# kept\ndataset: d\nsource: d\nfields:\n  # a comment\n  Nit:\n    column: nit\n    type: text\n    roles:\n      - entity\n  Email: { column: email, type: text }\n";

    #[test]
    fn block_and_flow_entries_are_edited_in_place() {
        let mut m = MappingText::new(BLOCK);
        assert_eq!(m.field_value("Nit", "roles").as_deref(), Some("[entity]"));
        m.set_field_value("Nit", "roles", Some("[entity, document_number]"))
            .unwrap();
        m.set_field_value("Nit", "description", Some("\"El NIT\""))
            .unwrap();
        m.set_field_value("Email", "expires", Some("true")).unwrap();
        m.add_field(
            "Saldo",
            &[
                ("column".into(), "saldo".into()),
                ("type".into(), "number".into()),
            ],
        )
        .unwrap();
        m.set_top("key", Some("[Nit]")).unwrap();
        m.set_top("dashboard", Some("false")).unwrap();
        let text = m.text();
        assert!(text.starts_with("# kept\n"));
        assert!(
            text.contains("    roles: [entity, document_number]\n    description: \"El NIT\"\n")
        );
        assert!(text.contains("  Email: { column: email, type: text, expires: true }\n"));
        assert!(text.ends_with("  Saldo: { column: saldo, type: number }\n"));
        assert!(text.contains("key: [Nit]\ndashboard: false\nfields:\n  # a comment\n"));
        let mut m = MappingText::new(&text);
        m.remove_field("Nit").unwrap();
        m.set_top("dashboard", None).unwrap();
        assert!(!m.text().contains("Nit:") && !m.text().contains("dashboard"));
        assert_eq!(
            m.remove_field("Nope"),
            Err(MappingEditError::NoField("Nope".into()))
        );
    }
}
