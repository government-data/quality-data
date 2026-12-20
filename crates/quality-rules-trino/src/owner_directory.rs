//! The owners' directory (decision 0098, ruling 1): on the owners'
//! dataset, each owner code with its e-mail, group and whether it is
//! active, read at each evaluated cut and handed to the core, which links
//! each person whose e-mail matches to that owner code. A values read,
//! run as the job's own user: its rows go to the core's values route,
//! never into the report or a log. In pages of [`DIRECTORY_PAGE`] codes,
//! ordered by code.

use quality::mapping::{FieldRole, Mapping};

use crate::active::active_records;
use crate::icd::role;
use crate::{quoted, Error, Statement};

/// The codes of one page.
pub const DIRECTORY_PAGE: u64 = 1_000;
/// The most pages one evaluate reads: the codes past them are not linked.
pub const DIRECTORY_PAGES: u64 = 10;

/// The columns of a page, as `(name, Trino type)`.
pub const DIRECTORY_COLUMNS: [(&str, &str); 5] = [
    ("owner", "varchar"),
    ("email", "varchar"),
    ("group_code", "varchar"),
    ("active", "boolean"),
    ("name", "varchar"),
];

fn trimmed(name: &str) -> Result<String, Error> {
    Ok(format!(
        "NULLIF(trim(BOTH ' ' FROM CAST({} AS VARCHAR)), '')",
        quoted(name)?
    ))
}

/// Page `page` (from 0) of the directory over `silver`, the cut's rows, if
/// the mapping is the owners' (it marks `owner_email` and is keyed by
/// the owner code alone): each code trimmed as a dimension's group is,
/// its e-mail trimmed and in lower case, its group trimmed, whether it is
/// active (`NULL` without an `active` field) and its name (its
/// `display_name` fields joined, decision 0112).
pub fn owner_directory(
    silver: &str,
    mapping: &Mapping,
    page: u64,
) -> Result<Option<Statement>, Error> {
    let (Some(email), [key]) = (role(mapping, FieldRole::OwnerEmail), &mapping.key[..]) else {
        return Ok(None);
    };
    let group = match role(mapping, FieldRole::OwnerGroup) {
        Some(o) => trimmed(o)?,
        None => "CAST(NULL AS VARCHAR)".into(),
    };
    let active = match active_records(mapping)? {
        Some(a) => format!("COALESCE({a}, FALSE)"),
        None => "CAST(NULL AS BOOLEAN)".into(),
    };
    Ok(Some(Statement {
        sql: format!(
            "SELECT owner, max(email) AS email, max(group_code) AS group_code, \
             bool_or(active) AS active, max(name) AS name FROM (SELECT {code} AS owner, \
             lower({mail}) AS email, {group} AS group_code, {active} AS active, \
             {name} AS name FROM {silver}) a \
             WHERE a.owner IS NOT NULL GROUP BY owner ORDER BY owner \
             OFFSET {offset} LIMIT {DIRECTORY_PAGE}",
            code = trimmed(key)?,
            mail = trimmed(email)?,
            name = crate::gold_owner_records::display_name(mapping)?,
            offset = page * DIRECTORY_PAGE,
        ),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNERS: &str = "dataset: owners
source: owners
key: [Code]
fields:
  Code: { column: code, type: text }
  State: { column: state, type: text, roles: [active], active_values: [ACTIVE] }
  Group: { column: group, type: text, roles: [owner_group] }
  Mail: { column: mail, type: text, roles: [owner_email] }
";

    const CLIENTS: &str = "dataset: clients
source: clients
key: [Doc]
fields:
  Doc: { column: doc, type: text }
  Owner: { column: owner, type: text, roles: [dimension, owner] }
";

    #[test]
    fn a_page_of_codes_with_their_mail_group_and_state() {
        let a = Mapping::parse(OWNERS).unwrap();
        let s = owner_directory("silver_rel", &a, 2).unwrap().unwrap().sql;
        assert!(s.contains("NULLIF(trim(BOTH ' ' FROM CAST(\"Code\" AS VARCHAR)), '') AS owner"));
        assert!(
            s.contains("lower(NULLIF(trim(BOTH ' ' FROM CAST(\"Mail\" AS VARCHAR)), '')) AS email")
        );
        assert!(s.contains("CAST(\"Group\" AS VARCHAR)), '') AS group_code, "));
        assert!(s.contains("AS active, "), "{s}");
        assert!(s.contains("AS name FROM silver_rel) a"), "{s}");
        assert!(
            s.contains("upper(trim(\"State\")) IN ('ACTIVE')") || s.contains("'ACTIVE'"),
            "{s}"
        );
        assert!(s.ends_with("ORDER BY owner OFFSET 2000 LIMIT 1000"), "{s}");
    }

    #[test]
    fn only_the_owners_dataset_has_one() {
        let c = Mapping::parse(CLIENTS).unwrap();
        assert!(owner_directory("s", &c, 0).unwrap().is_none());
        let a = Mapping::parse(&OWNERS.replace(", roles: [active], active_values: [ACTIVE]", ""))
            .unwrap();
        let s = owner_directory("s", &a, 0).unwrap().unwrap().sql;
        assert!(s.contains("CAST(NULL AS BOOLEAN) AS active"));
    }
}
