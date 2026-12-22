//! Databricks code for FE Atlas 0.3.0 objects: persisted-join SQL and training sets.
//!
//! * Persisted joins: the core's platform-neutral join `SELECT` (`featlas_core::join`), named
//!   with the deployment's Unity Catalog tables and physical columns and quoted for Databricks
//!   SQL. Written as `databricks/persisted_joins/<source>.sql`; nothing runs it.
//! * Training sets: Python calling `fe.create_training_set(df=spine, features=[...], label=...)`
//!   over the Feature Views of `create_features.py`. Databricks evaluates them as of each spine
//!   row's timestamp, which matches the spec only for features that map to Feature Views
//!   exactly, so a training set gets code only when every feature does; otherwise the reasons
//!   are written instead. Written as `databricks/training_sets/<id>.py` (and `.json`).
//!
//! This lives outside `databricks.rs` so the live-run pin on the lowering source is unchanged.
//! None of this output has been run against a live workspace yet.

use crate::databricks::{quote, table_name, IMPLEMENTATION, VERSION};
use featlas_core::join::{join_select, JoinSql, Naming};
use featlas_core::model::{Deployment, Location, Project, Source, SourceBinding, TrainingSet};
use featlas_core::plan::{Plan, Step};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

fn binding<'a>(d: &'a Deployment, source: &str) -> Option<&'a SourceBinding> {
    d.source_bindings.iter().find(|b| b.source == source)
}

fn physical(b: Option<&SourceBinding>, column: &str) -> String {
    b.and_then(|b| b.column_mapping.get(column))
        .and_then(Value::as_str)
        .unwrap_or(column)
        .to_string()
}

/// The join SELECT for persisted-join source `source`, in Databricks SQL.
pub fn persisted_join_sql(p: &Project, d: &Deployment, source: &str) -> Result<JoinSql, String> {
    let table = |s: &Source| -> Result<String, String> {
        let b = binding(d, &s.id)
            .ok_or_else(|| format!("source {} has no binding in deployment {}", s.id, d.id))?;
        table_name(&b.location).map_err(|e| format!("source {}: {e}", s.id))
    };
    let column = |s: &Source, c: &str| physical(binding(d, &s.id), c);
    join_select(
        p,
        source,
        &Naming {
            table: &table,
            column: &column,
            quote: &quote,
        },
    )
}

/// Every persisted join of the project: `(files, report)`.
pub fn persisted_joins(p: &Project, d: &Deployment) -> (BTreeMap<String, String>, Value) {
    let mut files = BTreeMap::new();
    let mut joins = Vec::new();
    for s in p.sources.iter().filter(|s| s.persisted_join.is_some()) {
        match persisted_join_sql(p, d, &s.id) {
            Ok(j) => {
                let file = format!(
                    "databricks/persisted_joins/{}.sql",
                    s.id.replace(['/', '\\'], "_")
                );
                files.insert(file.clone(), j.sql);
                joins.push(json!({"source": s.id, "file": file, "notes": j.notes, "reasons": []}));
            }
            Err(e) => {
                joins.push(json!({"source": s.id, "file": null, "notes": [], "reasons": [e]}))
            }
        }
    }
    (
        files,
        json!({"schema": "featlas.databricks.persisted-joins/v1", "generator": format!("{IMPLEMENTATION}@{VERSION}"), "deployment": d.id, "joins": joins}),
    )
}

/// Entity keys of a planned feature, in its grouping order.
fn entity_key_order(plan: &Plan, feature: &str) -> Vec<String> {
    plan.logical
        .feature_sets
        .iter()
        .flat_map(|fs| &fs.features)
        .filter(|f| f.id == feature)
        .flat_map(|f| &f.steps)
        .find_map(|s| match s {
            Step::Group { keys } => Some(keys.iter().map(|k| k.entity_key.clone()).collect()),
            _ => None,
        })
        .unwrap_or_default()
}

fn py(s: &str) -> String {
    serde_json::to_string(s).expect("string serialises")
}

/// Code for one training set. `mappings` are the Feature View mappings
/// (`featlas.databricks.feature-views/v1`) of this deployment's feature sets.
/// Returns `(report, python source when every feature maps)`.
pub fn training_set(
    p: &Project,
    d: &Deployment,
    plan: &Plan,
    ts: &TrainingSet,
    mappings: &[&Value],
) -> (Value, Option<String>) {
    let by_feature: BTreeMap<&str, &Value> = mappings
        .iter()
        .flat_map(|m| m["features"].as_array().into_iter().flatten())
        .filter_map(|f| f["feature"].as_str().map(|id| (id, f)))
        .collect();
    let mut reasons: Vec<String> = Vec::new();
    let mut definitions = Vec::new();
    for f in &ts.features {
        if let Some(msg) = featlas_core::drafts::refusal(p, &f.feature) {
            reasons.push(msg);
            continue;
        }
        match by_feature.get(f.feature.as_str()) {
            None => reasons.push(format!("{} is not in a feature set of deployment {} with feature_api: feature_views", f.feature, d.id)),
            Some(m) if m["api"] != "feature_views" => reasons.push(format!(
                "{} is not a Feature View ({}); create_training_set would not compute the spec's value",
                f.feature,
                m["reasons"].as_array().map(|r| r.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; ")).unwrap_or_default()
            )),
            Some(m) => definitions.push((f.feature.as_str(), &m["definition"])),
        }
    }
    if ts.spine.labels.len() > 1 {
        reasons.push(format!(
            "Databricks training sets take one label column; this one has {}",
            ts.spine.labels.len()
        ));
    }
    if ts.spine.timestamp_column.is_none() {
        reasons.push("the spine has no timestamp column, so create_training_set could not read the features as of each row's time".into());
    }
    let spine_binding = binding(d, &ts.spine.source);
    let spine_table = match spine_binding.map(|b| &b.location) {
        Some(loc @ Location::Table { .. }) => table_name(loc)
            .map_err(|e| reasons.push(format!("spine source {}: {e}", ts.spine.source)))
            .ok(),
        _ => {
            reasons.push(format!(
                "spine source {} has no table binding in deployment {}",
                ts.spine.source, d.id
            ));
            None
        }
    };
    // Every Feature View must join on the same entity and timeseries column names.
    let timeseries: BTreeSet<&str> = definitions
        .iter()
        .filter_map(|(_, def)| def["timeseries_column"].as_str())
        .collect();
    if timeseries.len() > 1 {
        reasons.push(format!("the Feature Views use different timeseries columns ({}); one spine column cannot match them all", timeseries.iter().copied().collect::<Vec<_>>().join(", ")));
    }
    let mut entity_cols: BTreeMap<String, String> = BTreeMap::new();
    for (fid, def) in &definitions {
        let keys = entity_key_order(plan, fid);
        let cols: Vec<&str> = def["entity"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        for (k, c) in keys.iter().zip(cols) {
            match entity_cols.get(k) {
                Some(prev) if prev != c => reasons.push(format!(
                    "entity key {k} is column {prev} in one Feature View and {c} in another"
                )),
                _ => {
                    entity_cols.insert(k.clone(), c.to_string());
                }
            }
        }
    }
    let label = ts.spine.labels.first().map(|l| physical(spine_binding, l));
    for (fid, def) in &definitions {
        let fsrc = p
            .feature(fid)
            .and_then(|f| f.inputs.first())
            .map(|i| i.source.clone())
            .unwrap_or_default();
        if let (Some(b), Some(label)) = (binding(d, &fsrc), label.as_deref()) {
            if b.column_mapping.values().any(|v| v.as_str() == Some(label)) {
                reasons.push(format!("label column {label} has the same name as a column of {} (source of {fid}); Databricks requires distinct names", def["source"]["table_name"].as_str().unwrap_or("?")));
            }
        }
    }
    reasons.sort();
    reasons.dedup();
    let mut report = json!({
        "schema": "featlas.databricks.training-set/v1",
        "generator": format!("{IMPLEMENTATION}@{VERSION}"),
        "plan_digest": plan.plan_digest,
        "training_set": ts.id, "version": ts.version,
        "features": ts.features.iter().map(|f| &f.feature).collect::<Vec<_>>(),
        "reasons": reasons,
    });
    if !report["reasons"].as_array().unwrap().is_empty() {
        return (report, None);
    }
    let ts_col = timeseries
        .into_iter()
        .next()
        .unwrap_or_default()
        .to_string();
    let mut select = Vec::new();
    let mut exclude = Vec::new();
    for k in &ts.spine.entity_keys {
        let target = entity_cols
            .get(&k.entity_key)
            .cloned()
            .unwrap_or_else(|| k.entity_key.clone());
        select.push(format!(
            "        F.col({}).alias({}),",
            py(&physical(spine_binding, &k.column)),
            py(&target)
        ));
        exclude.push(py(&target));
    }
    select.push(format!(
        "        F.col({}).alias({}),",
        py(&physical(
            spine_binding,
            ts.spine.timestamp_column.as_deref().unwrap_or_default()
        )),
        py(&ts_col)
    ));
    exclude.push(py(&ts_col));
    if let Some(label) = &label {
        select.push(format!("        F.col({}),", py(label)));
    }
    let code = format!(
        r#"# Generated by {IMPLEMENTATION}@{VERSION} from plan {digest}. Do not edit: regenerate from the spec.
# Databricks training set {id}@{version}: every feature is evaluated as of each spine row's
# timestamp (create_training_set, point in time). All features are Feature Views that compute
# the spec's value; see training_sets/{id}.json.

from databricks.feature_engineering import FeatureEngineeringClient
from pyspark.sql import functions as F

SPINE_TABLE = {table}
FEATURES = [{features}]
LABEL = {label}


def spine(spark):
    """Spine rows, with the key and timestamp columns named as the Feature Views declare them."""
    return spark.table(SPINE_TABLE).select(
{select}
    )


def create_training_set(features, fe=None, spark=None):
    """features: {{featlas feature id: Feature}}, for example create_features() of each feature set."""
    if spark is None:
        from pyspark.sql import SparkSession

        spark = SparkSession.getActiveSession()
    fe = fe or FeatureEngineeringClient()
    return fe.create_training_set(
        df=spine(spark),
        features=[features[f] for f in FEATURES],
        label=LABEL,
        exclude_columns=[{exclude}],
    )
"#,
        digest = plan.plan_digest,
        id = ts.id,
        version = ts.version,
        table = py(spine_table.as_deref().unwrap_or_default()),
        features = ts
            .features
            .iter()
            .map(|f| py(&f.feature))
            .collect::<Vec<_>>()
            .join(", "),
        label = label.as_deref().map(py).unwrap_or_else(|| "None".into()),
        select = select.join("\n"),
        exclude = exclude.join(", "),
    );
    report["file"] = json!(format!("databricks/training_sets/{}.py", ts.id));
    (report, Some(code))
}
