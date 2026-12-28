//! The people's neutral grants (decision 0089, step 5; ruling 23; its
//! amendment of 2026-12-01): what each person may read of gold and of the
//! datasets' silver, in the shape of the job users' grants
//! ([`crate::job_grants::Grant`]), for `engine-trino`'s rules merge to
//! write as Trino rules. A person may read gold's rows of the datasets they
//! may `quality:ViewResults` on (`pipeline/<dataset>`), and the silver
//! tables of those of them whose values they may also see whole
//! (`quality:ViewPersonalData`, decision 0064: a silver column is a value
//! of the source), as the platform's IAM answers through
//! [`contracts::Grantees`]. Never bronze, never a source. Names and
//! account ids only.

use std::collections::{BTreeMap, BTreeSet};

use contracts::Grantees;

use crate::job_grants::{gold_by_dataset, is_name, Grant, Privilege};
use crate::layers::namespaces;
use crate::owner_grants::{
    owners_only, personal_datasets, reading_all, records_grant, Owners, Scopes,
};
use crate::rule_test::PERSONAL;

/// The action that gives a dataset's results.
pub const VIEW: &str = "quality:ViewResults";

/// What people read in gold (decision 0090, ruling 73): its results and
/// their current-run views, and the entities only through the aggregate
/// views; never `entity_icd` (one row per entity), its view or the jobs'
/// counts.
pub const PEOPLE_GOLD: &[&str] = &[
    "run_summary",
    "rule_results",
    "dimension_values",
    "field_quality",
    "group_metrics",
    "distribution_checks",
    "cells",
    "queue_findings",
    "findings",
    "finding_groups",
    "remediation_slas",
    "dataset_charts",
    "chart_dimensions_by_field",
    "chart_dimensions_by_cut",
    "chart_trend_by_cut",
    "chart_conformity_by_rule",
    "chart_failures_by_dimension",
    "chart_failures_by_field",
    "chart_lowest_icd",
    "chart_owner_score",
    "chart_owner_fields",
    "chart_owner_timeline",
    "chart_owner_groups",
    "chart_campaign_progress",
    "owner_labels",
    "chart_icd_distribution",
    "chart_bands_by_segment",
    "chart_band_transitions",
    "chart_update_recency",
    "chart_profiling",
    "chart_sfc_view",
    "chart_groups_p_chart",
    "chart_largest_groups",
    "chart_groups_changed",
    "chart_outliers_by_group",
    "chart_psi_by_decile",
    "chart_remediation_queues",
    "chart_email_domains",
    "current_run",
    "v_run_summary",
    "v_rule_results",
    "v_dimension_values",
    "v_field_quality",
    "v_group_metrics",
    "v_distribution_checks",
    "v_cells",
    "v_queue_findings",
    "v_findings",
    "v_finding_groups",
    "v_dataset_charts",
    "v_chart_dimensions_by_field",
    "v_chart_dimensions_by_cut",
    "v_chart_trend_by_cut",
    "v_chart_conformity_by_rule",
    "v_chart_failures_by_dimension",
    "v_chart_failures_by_field",
    "v_chart_lowest_icd",
    "v_chart_owner_score",
    "v_chart_owner_fields",
    "v_chart_owner_timeline",
    "v_chart_owner_groups",
    "v_chart_campaign_progress",
    "v_owner_group",
    "v_owner_labels",
    "dataset_dashboards",
    "v_dataset_dashboards",
    "v_chart_icd_distribution",
    "v_chart_bands_by_segment",
    "v_chart_band_transitions",
    "v_chart_update_recency",
    "v_chart_profiling",
    "v_chart_sfc_view",
    "v_chart_groups_p_chart",
    "v_chart_largest_groups",
    "v_chart_groups_changed",
    "v_chart_outliers_by_group",
    "v_chart_psi_by_decile",
    "v_chart_remediation_queues",
    "v_chart_email_domains",
    "v_icd_distribution",
    "v_band_transitions",
    "v_bands_by_segment",
];

/// The resource of a dataset.
fn resource(dataset: &str) -> String {
    format!("pipeline/{dataset}")
}

/// One grant per person who may view the results of at least one of
/// `datasets`: `{subject: person-<account>, namespace: quality_gold,
/// tables: [PEOPLE_GOLD], privileges: [SELECT], rows: {column: dataset,
/// in: [...]}}` (gold's views with no `dataset` column in a grant of their
/// own, unfiltered: [`crate::job_grants::GOLD_WITHOUT_DATASET`]); then, for each of those datasets that has a silver table
/// (`silver` names them) and whose personal data the person may see, one
/// `{subject, namespace: <dataset>_silver, tables: [*], privileges:
/// [SELECT]}`. Silver's schema is the dataset's, so it needs no row
/// filter. A dataset whose name the merge would refuse gets no grant.
/// The owners' rows follow [`crate::owner_grants`], their records to
/// correct [`crate::owner_grants::records_grant`].
pub async fn people_grants(
    grantees: &dyn Grantees,
    datasets: &[String],
    silver: &[String],
    owners: &Owners,
) -> Result<Vec<Grant>, String> {
    let named: Vec<&String> = datasets.iter().filter(|d| is_name(d)).collect();
    let resources: Vec<String> = named.iter().map(|d| resource(d)).collect();
    let allowed = grantees.allowed(VIEW, &resources).await?;
    let layered: Vec<&String> = named
        .iter()
        .copied()
        .filter(|d| silver.contains(d))
        .collect();
    let personal: BTreeMap<String, Vec<String>> = if layered.is_empty() {
        BTreeMap::new()
    } else {
        let asked: Vec<String> = layered.iter().map(|d| resource(d)).collect();
        grantees
            .allowed(PERSONAL, &asked)
            .await?
            .into_iter()
            .map(|g| (g.account, g.resources))
            .collect()
    };
    let scopes = Scopes::of(grantees).await?;
    let mut viewers = BTreeSet::new();
    let mut out = Vec::new();
    for g in allowed {
        let values: Vec<String> = named
            .iter()
            .filter(|d| g.resources.contains(&resource(d)))
            .map(|d| (*d).clone())
            .collect();
        if values.is_empty() {
            continue;
        }
        viewers.insert(g.account.clone());
        let subject = format!("person-{}", g.account);
        let sees = personal.get(&g.account);
        let silvers: Vec<Grant> = layered
            .iter()
            .filter(|d| values.contains(d))
            .filter(|d| sees.is_some_and(|r| r.contains(&resource(d))))
            .map(|d| silver_grant(&subject, d))
            .collect();
        let mut records = personal_datasets(&personal, &g.account);
        if !scopes.reads_all(&g.account) {
            records.retain(|d| values.contains(d));
        }
        out.push(records_grant(
            &subject, &g.account, &scopes, owners, records,
        ));
        if scopes.reads_all(&g.account) {
            out.extend(reading_all(&subject, PEOPLE_GOLD, &values, owners));
        } else {
            out.extend(gold_by_dataset(&subject, PEOPLE_GOLD, values));
        }
        out.extend(silvers);
    }
    out.extend(owners_only(&scopes, &viewers, owners, &personal));
    Ok(out)
}

/// `subject`'s `SELECT` on every table of `dataset`'s silver schema.
fn silver_grant(subject: &str, dataset: &str) -> Grant {
    let [_, silver] = namespaces(dataset);
    Grant {
        subject: subject.into(),
        namespace: silver,
        tables: vec!["*".into()],
        privileges: vec![Privilege::Select],
        rows: None,
        masked: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use contracts::Grantee;

    use super::*;
    use crate::job_grants::{GOLD, GOLD_WITHOUT_DATASET};
    use crate::owner_grants::RECORDS_GOLD;

    /// Ana may view `ventas` and `pagos` and see every dataset's personal
    /// data; Bea may view every dataset and see none; Cy may see `ventas`'
    /// personal data but view no result.
    struct Three;

    #[async_trait]
    impl Grantees for Three {
        async fn allowed(
            &self,
            action: &str,
            resources: &[String],
        ) -> Result<Vec<Grantee>, String> {
            let of = |account: &str, names: &[&str]| Grantee {
                account: account.into(),
                resources: resources
                    .iter()
                    .filter(|r| names.is_empty() || names.iter().any(|n| r.ends_with(n)))
                    .cloned()
                    .collect(),
            };
            Ok(match action {
                VIEW => vec![of("a1", &["/ventas", "/pagos"]), of("b2", &[])],
                PERSONAL => vec![of("a1", &[]), of("c3", &["/ventas"])],
                crate::owner_grants::VIEW_ALL
                | crate::owner_grants::VIEW_OWN
                | crate::owner_grants::VIEW_GROUP => vec![],
                other => panic!("asked {other}"),
            })
        }
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_string()).collect()
    }

    #[tokio::test]
    async fn each_person_reads_gold_s_rows_of_the_datasets_they_may_view() {
        let datasets = names(&["ventas", "compras", "pagos", "Not-A-Name"]);
        let grants = people_grants(
            &Three,
            &datasets,
            &names(&["ventas", "compras"]),
            &Owners::default(),
        )
        .await
        .unwrap();
        let records: Vec<&Grant> = grants.iter().filter(|g| g.tables == RECORDS_GOLD).collect();
        // No client dataset here: nobody reads a record.
        assert_eq!(records.len(), 2);
        assert!(records
            .iter()
            .all(|g| g.rows.as_ref().unwrap().values.is_empty()));
        let grants: Vec<Grant> = grants
            .into_iter()
            .filter(|g| g.tables != RECORDS_GOLD)
            .collect();
        let gold: Vec<(String, Vec<String>)> = grants
            .iter()
            .filter(|g| g.namespace == GOLD && g.rows.is_some())
            .map(|g| (g.subject.clone(), g.rows.clone().unwrap().values))
            .collect();
        assert_eq!(
            gold,
            [
                ("person-a1".to_string(), names(&["ventas", "pagos"])),
                (
                    "person-b2".to_string(),
                    names(&["ventas", "compras", "pagos"])
                ),
            ]
        );
        let tables = &grants[0].tables;
        assert!(!tables
            .iter()
            .any(|t| t.contains("entity") || t == "job_counts" || t == "*"));
        let filtered: Vec<&str> = PEOPLE_GOLD
            .iter()
            .copied()
            .filter(|t| !GOLD_WITHOUT_DATASET.contains(t))
            .collect();
        let json = serde_json::to_value(&grants[0]).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "subject": "person-a1", "namespace": "quality_gold",
                "tables": filtered, "privileges": ["SELECT"],
                "rows": { "column": "dataset", "in": ["ventas", "pagos"] } })
        );
        // The groups' view has no `dataset`: its own grant, no filter (its
        // rows come through the reader's filter on the tables under it).
        assert_eq!(
            serde_json::to_value(&grants[1]).unwrap(),
            serde_json::json!({ "subject": "person-a1", "namespace": "quality_gold",
                "tables": GOLD_WITHOUT_DATASET, "privileges": ["SELECT"] })
        );
    }

    #[tokio::test]
    async fn silver_only_of_a_viewed_dataset_whose_personal_data_they_see() {
        let datasets = names(&["ventas", "compras", "pagos"]);
        let grants = people_grants(
            &Three,
            &datasets,
            &names(&["ventas", "compras"]),
            &Owners::default(),
        )
        .await
        .unwrap();
        let silver: Vec<serde_json::Value> = grants
            .iter()
            .filter(|g| g.namespace != GOLD)
            .map(|g| serde_json::to_value(g).unwrap())
            .collect();
        // Ana: `ventas` (viewed, seen whole, has silver); not `pagos` (no
        // silver) nor `compras` (not viewed). Bea: no personal data. Cy:
        // no result viewed.
        assert_eq!(
            silver,
            [
                serde_json::json!({ "subject": "person-a1", "namespace": "ventas_silver",
                "tables": ["*"], "privileges": ["SELECT"] })
            ]
        );
        assert!(grants.iter().all(|g| g.subject != "person-c3"
            && !g.namespace.ends_with("_bronze")
            && !g.namespace.starts_with("src_")));
    }

    /// The IAM is asked for personal data only when some dataset has silver.
    #[tokio::test]
    async fn no_silver_asks_no_personal_data() {
        struct ViewOnly;
        #[async_trait]
        impl Grantees for ViewOnly {
            async fn allowed(&self, action: &str, r: &[String]) -> Result<Vec<Grantee>, String> {
                if action.contains("Own") {
                    return Ok(vec![]);
                }
                assert_eq!(action, VIEW);
                Ok(vec![Grantee {
                    account: "a1".into(),
                    resources: r.to_vec(),
                }])
            }
        }
        let grants = people_grants(&ViewOnly, &names(&["ventas"]), &[], &Owners::default())
            .await
            .unwrap();
        assert_eq!(grants.len(), 3);
        assert_eq!(grants[0].tables, RECORDS_GOLD);
        assert!(grants[1..].iter().all(|g| g.namespace == GOLD));
    }
}
