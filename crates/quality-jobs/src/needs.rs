//! Which earlier statements a statement that may run beside others waits
//! for (its `needs`): those it takes a value or a count from, and those
//! whose table it touches in a way the order matters for. A table is
//! named in the SQL as `"<schema>"."<table>"`; a statement writes the one
//! after `INSERT INTO` or `DELETE FROM`, and reads every written table it
//! names elsewhere. Two statements depend on each other when one writes a
//! table the other reads, or both write it and one deletes. Two inserts
//! into one table do not: the job runner holds the table's lock around
//! each, so their commits never meet. A statement that is neither an
//! `INSERT`, a `DELETE` nor a read waits for every earlier one, and every
//! later one waits for it.

use quality::bundle::{tokens, BundleStatement, Placeholder};

/// What a statement's dependencies are worked out from besides its SQL.
#[derive(Debug, Default, Clone)]
pub(crate) struct Facts {
    /// It reads only its own step of `job_counts` (a bare count read
    /// back), so the other steps' inserts do not touch what it reads.
    pub(crate) keyed_counts: bool,
    /// Statements it waits for beyond what its SQL shows.
    pub(crate) also: Vec<String>,
}

const JOB_COUNTS: &str = "\"quality_gold\".\"job_counts\"";

/// What a statement does to tables.
enum Touch<'a> {
    /// A read: it names tables only to read them.
    Read(&'a str),
    /// `INSERT INTO` or `DELETE FROM` (`delete`) the table, then the rest.
    Write {
        table: &'a str,
        delete: bool,
        rest: &'a str,
    },
    /// Anything else (a layout change, an `optimize`): ordered with all.
    Other,
}

fn touch(sql: &str) -> Touch<'_> {
    let (rest, delete) = if let Some(r) = sql.strip_prefix("INSERT INTO ") {
        (r, false)
    } else if let Some(r) = sql.strip_prefix("DELETE FROM ") {
        (r, true)
    } else {
        let head: String = sql.trim_start().chars().take(6).collect();
        let head = head.to_ascii_lowercase();
        return if head.starts_with("select") || head.starts_with("with") {
            Touch::Read(sql)
        } else {
            Touch::Other
        };
    };
    match three_part(rest) {
        Some((table, rest)) => Touch::Write {
            table,
            delete,
            rest,
        },
        None => Touch::Other,
    }
}

/// `"a"."b"."c"` at the start of `s`: `"b"."c"` and what follows.
fn three_part(s: &str) -> Option<(&str, &str)> {
    let mut end = 0;
    let mut second = None;
    for part in 0..3 {
        let rest = &s[end..];
        if !rest.starts_with('"') {
            return None;
        }
        let close = rest[1..].find('"')? + 2;
        if part == 1 {
            second = Some(end);
        }
        end += close;
        if part < 2 {
            if !s[end..].starts_with('.') {
                return None;
            }
            end += 1;
        }
    }
    Some((&s[second?..end], &s[end..]))
}

/// The SQL a statement reads tables in.
fn reading<'a>(t: &Touch<'a>) -> &'a str {
    match t {
        Touch::Read(sql) => sql,
        Touch::Write { rest, .. } => rest,
        Touch::Other => "",
    }
}

/// Whether `later` must wait for `earlier`, by the tables they touch.
fn ordered(
    (earlier, ef): (&BundleStatement, &Facts),
    (later, lf): (&BundleStatement, &Facts),
) -> bool {
    let (e, l) = (touch(&earlier.sql), touch(&later.sql));
    if matches!(e, Touch::Other) || matches!(l, Touch::Other) {
        return true;
    }
    // A keyed count read and an insert into job_counts do not meet.
    let reads = |t: &Touch<'_>, f: &Facts, table: &str, delete: bool| {
        let keyed = f.keyed_counts && table == JOB_COUNTS && !delete;
        !keyed && reading(t).contains(table)
    };
    if let Touch::Write { table, delete, .. } = e {
        if reads(&l, lf, table, delete) {
            return true;
        }
    }
    if let Touch::Write { table, delete, .. } = l {
        if reads(&e, ef, table, delete) {
            return true;
        }
    }
    match (&e, &l) {
        (
            Touch::Write {
                table: a,
                delete: da,
                ..
            },
            Touch::Write {
                table: b,
                delete: db,
                ..
            },
        ) => a == b && (*da || *db),
        _ => false,
    }
}

/// The `needs` of the last of `statements` (those since the stretch that
/// may run side by side began), in bundle order.
pub(crate) fn needs(
    statements: &[BundleStatement],
    facts: &[Facts],
    placeholders: &[Placeholder],
) -> Vec<String> {
    let Some((last, earlier)) = statements.split_last() else {
        return Vec::new();
    };
    let lf = facts.last().cloned().unwrap_or_default();
    let sources: Vec<&str> = tokens(&last.sql)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|n| placeholders.iter().find(|p| p.name == n))
        .filter_map(|p| p.from.as_ref().map(|f| f.statement.as_str()))
        .collect();
    let guard = last.only_if_rows.as_ref().map(|g| g.after.as_str());
    earlier
        .iter()
        .zip(facts)
        .filter(|(e, ef)| {
            let id = e.id.as_str();
            sources.contains(&id)
                || guard == Some(id)
                || lf.also.iter().any(|a| a == id)
                || ordered((e, ef), (last, &lf))
        })
        .map(|(e, _)| e.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality::bundle::{Expect, OnlyIfRows, RunAs};

    fn st(id: &str, sql: &str) -> BundleStatement {
        BundleStatement {
            id: id.into(),
            sql: sql.into(),
            expects: Expect::insert(),
            run_as: RunAs::Job,
            reads_source: false,
            only_if_rows: None,
            lock: None,
            needs: None,
        }
    }

    fn of(list: &[BundleStatement], facts: &[Facts]) -> Vec<String> {
        needs(list, facts, &[])
    }

    const RR: &str = "INSERT INTO \"lake\".\"quality_gold\".\"rule_results\" SELECT 1";
    const FQ: &str = "INSERT INTO \"lake\".\"quality_gold\".\"field_quality\" SELECT 1";

    #[test]
    fn inserts_into_one_table_or_two_run_side_by_side() {
        let list = [st("a", RR), st("b", RR), st("c", FQ)];
        let f = vec![Facts::default(); 3];
        assert!(of(&list[..2], &f[..2]).is_empty());
        assert!(of(&list, &f).is_empty());
    }

    #[test]
    fn a_reader_waits_for_the_writers_of_what_it_reads() {
        let chart = "INSERT INTO \"lake\".\"quality_gold\".\"chart_x\" SELECT * FROM \
                     \"lake\".\"quality_gold\".\"rule_results\" WHERE run_id = 'r'";
        let list = [st("a", RR), st("b", FQ), st("c", chart)];
        assert_eq!(
            of(
                &list,
                &[Facts::default(), Facts::default(), Facts::default()]
            ),
            ["a"]
        );
    }

    #[test]
    fn a_delete_and_any_other_touch_of_its_table_keep_their_order() {
        let count =
            "SELECT count(*) FROM \"lake\".\"quality_gold\".\"rule_results\" WHERE run_id = 'r'";
        let delete = "DELETE FROM \"lake\".\"quality_gold\".\"rule_results\" WHERE run_id = 'r'";
        let mut del = st("del", delete);
        del.only_if_rows = Some(OnlyIfRows {
            after: "rows".into(),
        });
        let list = [st("rows", count), del, st("ins", RR)];
        let f = vec![Facts::default(); 3];
        assert_eq!(of(&list[..2], &f[..2]), ["rows"]);
        // The insert waits for the delete (both write) and the count (it reads).
        assert_eq!(of(&list, &f), ["rows", "del"]);
    }

    #[test]
    fn a_bare_count_read_waits_for_its_own_insert_only() {
        let ins = |step: &str| {
            format!(
                "INSERT INTO \"lake\".\"quality_gold\".\"job_counts\" (dataset, run, step, n) \
                 SELECT 'd', 'r', '{step}', 1"
            )
        };
        let read = |step: &str| {
            format!(
                "SELECT n FROM \"lake\".\"quality_gold\".\"job_counts\" WHERE dataset = 'd' \
                 AND run = 'r' AND step = '{step}'"
            )
        };
        let list = [
            st("a_count", &ins("a")),
            st("a_rows", &read("a")),
            st("b_count", &ins("b")),
            st("b_rows", &read("b")),
        ];
        let keyed = |id: &str| Facts {
            keyed_counts: true,
            also: vec![id.into()],
        };
        let f = [
            Facts::default(),
            keyed("a_count"),
            Facts::default(),
            keyed("b_count"),
        ];
        assert!(of(&list[..3], &f[..3]).is_empty());
        assert_eq!(of(&list, &f), ["b_count"]);
    }

    #[test]
    fn a_statement_that_is_no_read_nor_write_is_ordered_with_all() {
        let list = [
            st("a", RR),
            st("b", "ALTER TABLE x ADD COLUMN y int"),
            st("c", FQ),
        ];
        let f = vec![Facts::default(); 3];
        assert_eq!(of(&list[..2], &f[..2]), ["a"]);
        // After it, through it.
        assert_eq!(of(&list, &f), ["b"]);
    }

    #[test]
    fn a_three_part_name_is_read_off_a_write() {
        assert_eq!(
            three_part("\"lake\".\"quality_gold\".\"rule_results\" SELECT"),
            Some(("\"quality_gold\".\"rule_results\"", " SELECT"))
        );
        assert_eq!(three_part("lake.x.y"), None);
    }
}
