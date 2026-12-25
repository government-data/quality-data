//! Building a bundle's statements in order: reads, counts, writes and the
//! deletes guarded by a count (`only_if_rows`, amendment A1). Between
//! [`Steps::side_by_side`] and [`Steps::in_order`] the statements may run
//! beside each other: each names in `needs` the earlier ones of the same
//! stretch it depends on (see [`crate::needs`]).

use quality::bundle::{
    BundleStatement, Expect, OnlyIfRows, Placeholder, PlaceholderFrom, PlaceholderType, RunAs,
};
use quality_rules_trino::{self as trino, Statement, COUNT_COLUMN};

use crate::CompileError;

/// The column Trino names an unaliased `count(*)`.
const COUNT: &str = "_col0";

#[derive(Debug, Default)]
pub(crate) struct Steps {
    pub(crate) placeholders: Vec<Placeholder>,
    pub(crate) statements: Vec<BundleStatement>,
    /// Where the statements that may run side by side began, if they may.
    side: Option<usize>,
    /// Per statement, what the dependencies are worked out from.
    facts: Vec<crate::needs::Facts>,
}

impl Steps {
    /// From here the statements may run beside each other, each after the
    /// earlier ones it depends on.
    pub(crate) fn side_by_side(&mut self) {
        if self.side.is_none() {
            self.side = Some(self.statements.len());
        }
    }

    /// From here each statement waits for every earlier one again.
    pub(crate) fn in_order(&mut self) {
        self.side = None;
    }

    /// The last statement pushed waits for `id` too (beyond what its SQL
    /// shows), and reads only its own step of `job_counts`.
    fn keyed_count_read(&mut self, id: &str) {
        if let Some(f) = self.facts.last_mut() {
            f.keyed_counts = true;
            f.also.push(id.to_owned());
        }
        self.renew_needs();
    }

    /// The last statement's `needs`, worked out again from its facts.
    fn renew_needs(&mut self) {
        let Some(start) = self.side else {
            return;
        };
        let n = self.statements.len() - 1;
        let needs = crate::needs::needs(
            &self.statements[start..],
            &self.facts[start..],
            &self.placeholders,
        );
        self.statements[n].needs = Some(needs);
    }

    fn push(&mut self, id: String, sql: String, expects: Expect, after: Option<String>) {
        // A count reads gold, which only the report user may (point 7.3:
        // a bare `SELECT` by a rule user is refused).
        let run_as = match expects {
            Expect::Rows { .. } => RunAs::Report,
            _ => RunAs::Job,
        };
        // A write into gold holds its table's mutex (ruling 92(b)).
        let lock = match expects {
            Expect::Count { .. } => quality::bundle::gold_lock(&sql),
            _ => None,
        };
        self.statements.push(BundleStatement {
            id,
            sql,
            expects,
            run_as,
            reads_source: false,
            lock,
            only_if_rows: after.map(|after| OnlyIfRows { after }),
            needs: None,
        });
        self.facts.push(crate::needs::Facts::default());
        self.renew_needs();
    }

    /// An `INSERT`.
    pub(crate) fn insert(&mut self, id: String, s: Statement) {
        self.push(id, s.sql, Expect::insert(), None);
    }

    /// A count, then the `DELETE` it guards: `<id>_rows`, then `<id>`.
    pub(crate) fn count_then_delete(&mut self, id: &str, count: Statement, delete: Statement) {
        let rows = format!("{id}_rows");
        let expects = Expect::Rows {
            columns: vec![(COUNT.into(), "bigint".into())],
            max_rows: 1,
        };
        self.push(rows.clone(), count.sql, expects, None);
        self.push(id.into(), delete.sql, Expect::delete(), Some(rows));
    }

    /// A `DELETE` as the job's own user, unguarded (one whose rows it may
    /// read itself: the checked domains, decision 0097).
    pub(crate) fn delete(&mut self, id: String, s: Statement) {
        self.push(id, s.sql, Expect::delete(), None);
    }

    /// An `INSERT` that runs only when the count read `after` showed rows.
    pub(crate) fn insert_after(&mut self, id: String, s: Statement, after: String) {
        self.push(id, s.sql, Expect::insert(), Some(after));
    }

    /// A `DELETE` that runs only when the count read `after` showed rows.
    pub(crate) fn delete_after(&mut self, id: String, s: Statement, after: String) {
        self.push(id, s.sql, Expect::delete(), Some(after));
    }

    /// A statement that answers only success (`CREATE`, `ALTER`), as the
    /// job's own user.
    pub(crate) fn done(&mut self, id: String, s: Statement) {
        self.push(id, s.sql, Expect::Done, None);
    }

    /// An `INSERT` that reads the source: the job runner sends the
    /// source's secrets with it as extra credentials (point 7.5).
    pub(crate) fn source_insert(&mut self, id: String, s: Statement) {
        self.push(id, s.sql, Expect::insert(), None);
        if let Some(last) = self.statements.last_mut() {
            last.reads_source = true;
        }
    }

    /// The last statement reads the source (its secrets go with it).
    pub(crate) fn source_reads_last(&mut self) {
        if let Some(last) = self.statements.last_mut() {
            last.reads_source = true;
        }
    }

    /// A read as the job's own user, which may read its own tables (an
    /// extract's bronze), unlike a rule user.
    pub(crate) fn job_read(&mut self, id: String, s: Statement, expects: Expect) {
        self.push(id, s.sql, expects, None);
        if let Some(last) = self.statements.last_mut() {
            last.run_as = RunAs::Job;
        }
    }

    /// A count of one load's rows (`n`), as the job's own user, read back
    /// for the load's watch (decision 0115).
    pub(crate) fn watch_count(&mut self, id: &str, s: Statement) {
        self.job_read(
            id.into(),
            s,
            Expect::Rows {
                columns: vec![("n".into(), "bigint".into())],
                max_rows: 1,
            },
        );
    }

    /// A count as the job's own user, then the `DELETE` it guards:
    /// `<id>_rows`, then `<id>` (a `maintain`'s superseded load or old
    /// scratch rows, which the report user may not read).
    pub(crate) fn job_count_then_delete(&mut self, id: &str, count: Statement, delete: Statement) {
        let rows = format!("{id}_rows");
        let expects = Expect::Rows {
            columns: vec![(COUNT.into(), "bigint".into())],
            max_rows: 1,
        };
        self.job_read(rows.clone(), count, expects);
        self.push(id.into(), delete.sql, Expect::delete(), Some(rows));
    }

    /// An `optimize`, read as the job's own user (it answers its metrics),
    /// holding `lock` when it rewrites a gold table (ruling 92(b)).
    pub(crate) fn optimize(&mut self, id: String, s: Statement, lock: Option<String>) {
        let expects = Expect::Rows {
            columns: trino::OPTIMIZE_COLUMNS
                .iter()
                .map(|(n, t)| ((*n).to_owned(), (*t).to_owned()))
                .collect(),
            max_rows: 16,
        };
        self.job_read(id, s, expects);
        if let Some(last) = self.statements.last_mut() {
            last.lock = lock;
        }
    }

    /// A read as the report user, its answer as `expects` says.
    pub(crate) fn read(&mut self, id: String, s: Statement, expects: Expect) {
        self.push(id, s.sql, expects, None);
    }

    /// A read of one row of one `bigint` named `column`, as the report user.
    pub(crate) fn read_one(&mut self, id: String, s: Statement, column: &str) {
        let expects = Expect::Rows {
            columns: vec![(column.into(), "bigint".into())],
            max_rows: 1,
        };
        self.push(id, s.sql, expects, None);
    }

    /// `{{name}}`, filled from `column` of the one-row answer of `statement`.
    pub(crate) fn placeholder(
        &mut self,
        name: &str,
        ty: PlaceholderType,
        statement: &str,
        column: &str,
    ) {
        self.placeholders.push(Placeholder {
            name: name.into(),
            ty,
            from: Some(PlaceholderFrom {
                statement: statement.into(),
                column: column.into(),
            }),
        });
    }

    /// A `{{name}}` token no answer fills: a person's typed document
    /// (ruling 102), from the run's document route, or the findings key,
    /// from the run's secrets channel.
    pub(crate) fn text_placeholder(&mut self, name: &str, ty: PlaceholderType) {
        self.placeholders.push(Placeholder {
            name: name.into(),
            ty,
            from: None,
        });
    }

    /// A count the job's own user may not read back (ruling 53): written
    /// into gold's `job_counts` as `<id>_count`, read back as the report
    /// user as `<id>_rows`, whose id it returns.
    pub(crate) fn bare_count(
        &mut self,
        dataset: &str,
        run: &str,
        id: &str,
        count: &Statement,
    ) -> Result<String, CompileError> {
        let read = format!("{id}_rows");
        self.insert(
            format!("{id}_count"),
            trino::count_into(dataset, run, id, count)?,
        );
        self.read_one(
            read.clone(),
            trino::count_read(dataset, run, id)?,
            COUNT_COLUMN,
        );
        self.keyed_count_read(&format!("{id}_count"));
        Ok(read)
    }
}
