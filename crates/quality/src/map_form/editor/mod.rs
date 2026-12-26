//! A mapped dataset in the form, a full editor (decision 0111, point 3):
//! [`read`] answers what `main` holds as the form shows it, with the
//! defaults' suggestions; [`save`] applies one change set.

pub mod changes;
pub mod field_use;
pub mod read;
pub mod save;

use std::collections::BTreeMap;

use axum::http::StatusCode;
use contracts::Caller;
use quality_columns::ColumnFacts;
use quality_dimensions::Catalog;
use quality_proposal::ColumnProposal;
use sqlx::PgPool;

use self::read::{Current, FieldOut, MapFormOut, MayOut, UnmappedOut};
use super::dto::Shown;
use super::{dto, Refused};
use crate::draft_api::{DraftCatalog, APPROVE, MANAGE};
use crate::edit_api::EDIT;
use crate::mapping::Mapping;
use crate::proposal::Patterns;

/// The dataset's files on `main`, parsed; 404 when it has none.
pub async fn current(catalog: &dyn DraftCatalog, dataset: &str) -> Result<Current, Refused> {
    let files = crate::rules_api::on_main(catalog, dataset)
        .await
        .map_err(|(code, error)| Refused::new(code, error))?
        .ok_or(Refused::new(StatusCode::NOT_FOUND, "not_found"))?;
    let mapping = Mapping::parse(&files.mapping)
        .map_err(|_| Refused::new(StatusCode::UNPROCESSABLE_ENTITY, "mapping"))?;
    let rules: BTreeMap<String, String> = files.rules.into_iter().collect();
    let parsed = rules
        .iter()
        .filter_map(|(f, y)| quality_rules::model::parse(y).ok().map(|p| (f.clone(), p)))
        .collect();
    let codes = rules
        .iter()
        .flat_map(|(f, y)| {
            quality_rules::lint::rules_code(&crate::rules_format::formatted(y))
                .into_iter()
                .map(move |r| ((f.clone(), r.id), r.code))
        })
        .collect();
    Ok(Current {
        dataset: dataset.to_string(),
        commit: files.commit,
        mapping_text: files.mapping,
        mapping,
        rules,
        parsed,
        codes,
    })
}

/// The table's columns in the source's last listing, by name with their
/// declared type (a file's provenance columns left out); none when it is
/// not listed.
pub async fn listed(
    pool: &PgPool,
    mapping: &Mapping,
) -> Result<BTreeMap<String, String>, sqlx::Error> {
    let Some(from) = &mapping.from else {
        return Ok(BTreeMap::new());
    };
    let from = &from.value;
    let Some(key) =
        crate::source_catalog::key_of(pool, &from.source, from.database(), false).await?
    else {
        return Ok(BTreeMap::new());
    };
    let listing = crate::source_tables::view(pool, &key).await?;
    let driver = crate::source_store::driver_of(pool, &from.source).await?;
    let (schema, name) = from.schema_and_table();
    Ok(listing
        .tables
        .into_iter()
        .find(|t| {
            crate::mapping::same_name(name, &t.name)
                && schema.is_none_or(|s| crate::mapping::same_name(s, &t.schema))
        })
        .map(|t| {
            t.columns
                .into_iter()
                .filter(|c| !crate::source_kind::is_provenance(driver.as_deref(), &c.name))
                .map(|c| (c.name, c.data_type))
                .collect()
        })
        .unwrap_or_default())
}

/// Whether `dataset` has a done cut: bronze keeps its first types.
pub async fn type_locked(pool: &PgPool, dataset: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM quality.cuts WHERE dataset = $1 AND state = 'done')",
    )
    .bind(dataset)
    .fetch_one(pool)
    .await
}

/// The proposals the server translates a save with: per mapped field and
/// per unmapped column.
#[derive(Debug)]
pub struct Proposals {
    pub fields: BTreeMap<String, ColumnProposal>,
    pub columns: BTreeMap<String, ColumnFacts>,
}

/// The server's own proposal for every mapped field and unmapped column
/// (binary ones left out).
pub fn proposals(
    cur: &Current,
    columns: &BTreeMap<String, String>,
    catalog: &Catalog,
) -> Proposals {
    let mapped: Vec<&str> = cur
        .mapping
        .fields
        .values()
        .map(|f| f.value.column.as_str())
        .collect();
    let fields = cur
        .mapping
        .fields
        .iter()
        .filter_map(|(name, f)| {
            let f = &f.value;
            let facts = read::facts_of(f, columns.get(&f.column).map(String::as_str));
            let flags = (cur.mapping.key.contains(name), f.negatives);
            read::proposed_for(facts, name, flags, catalog).map(|p| (name.clone(), p))
        })
        .collect();
    // A binary column is no field (no silver type reads bytes): never
    // offered unmapped, as the map's profile leaves it out.
    let columns = columns
        .iter()
        .filter(|(c, t)| !mapped.contains(&c.as_str()) && !crate::map_run::is_binary(t))
        .map(|(c, t)| (c.clone(), ColumnFacts::named(c, t)))
        .collect();
    Proposals { fields, columns }
}

fn field_out(cur: &Current, name: &str, p: Option<&ColumnProposal>, shown: Shown<'_>) -> FieldOut {
    let f = &cur.mapping.fields[name].value;
    let catalog = shown.catalog;
    let kind = serde_json::to_value(f.kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let mut out = FieldOut {
        field: name.to_string(),
        column: f.column.clone(),
        silver: kind,
        semantic: f.semantic.map(|s| s.name().to_string()),
        description: f.description.clone(),
        in_key: cur.mapping.key.iter().any(|k| k == name),
        expires: f.expires,
        negatives: f.negatives,
        negatives_option: p.is_some_and(|p| p.class == quality_columns::ColumnClass::Amount),
        roles: f.roles.iter().map(|r| r.name().to_string()).collect(),
        measures: read::field_measures(cur.measures(), name)
            .into_iter()
            .map(|d| d.name().to_string())
            .collect(),
        rules: read::field_rules(&cur.parsed, name)
            .into_iter()
            .map(|mut r| {
                r.code = cur.codes.get(&(r.file.clone(), r.id.clone())).cloned();
                r
            })
            .collect(),
        suggestions: read::SuggestionsOut::default(),
        addable: Vec::new(),
    };
    if let Some(p) = p {
        out.suggestions = read::suggestions(p, &out, shown);
        let date = read::timeliness_date(cur.measures());
        let all = quality_proposal::addable(p, catalog, date.as_deref());
        out.addable = dto::addable(name, &all, shown);
    }
    out
}

/// The form for `dataset` as `caller` may use it.
pub async fn read(
    (pool, catalog, patterns): (&PgPool, &dyn DraftCatalog, &Patterns),
    caller: &Caller,
    dataset: &str,
) -> Result<MapFormOut, Refused> {
    let internal = |e: sqlx::Error| {
        tracing::error!("map form: {e}");
        Refused::new(StatusCode::INTERNAL_SERVER_ERROR, "internal")
    };
    let cur = current(catalog, dataset).await?;
    let dims = crate::form_documents::catalog(pool)
        .await
        .map_err(internal)?;
    let columns = listed(pool, &cur.mapping).await.map_err(internal)?;
    let p = proposals(&cur, &columns, &dims);
    let texts = patterns.texts();
    let shown = Shown {
        catalog: &dims,
        language: super::language(),
        texts: &texts,
    };
    let date = read::timeliness_date(cur.measures());
    let fields = cur
        .mapping
        .fields
        .keys()
        .map(|name| field_out(&cur, name, p.fields.get(name), shown))
        .collect();
    let unmapped = p
        .columns
        .iter()
        .filter_map(|(c, facts)| {
            let field = quality_columns::field_name(c);
            let proposal = read::proposed_for(facts.clone(), &field, (false, false), &dims)?;
            Some(UnmappedOut {
                declared_type: facts.declared_type.clone(),
                proposal: dto::column(&proposal, shown, date.as_deref()),
            })
        })
        .collect();
    let governed = crate::form_documents::governed(pool)
        .await
        .map_err(internal)?;
    let table = cur.mapping.from.as_ref().map(|f| f.value.table.clone());
    Ok(MapFormOut {
        dataset: dataset.to_string(),
        commit: cur.commit.clone(),
        dashboard: cur.mapping.dashboard_shown(),
        dashboard_title: dto::dashboard_title(table.as_deref().unwrap_or(dataset)),
        table,
        key: cur.mapping.key.clone(),
        type_locked: type_locked(pool, dataset).await.map_err(internal)?,
        fields,
        unmapped,
        governed: governed.of(dataset),
        may: MayOut {
            manage: caller.can(MANAGE, &format!("dataset/{dataset}")),
            edit_rules: caller.can(EDIT, &format!("catalog/{dataset}")),
            approve: caller.can(APPROVE, &format!("catalog/{dataset}")),
        },
    })
}
