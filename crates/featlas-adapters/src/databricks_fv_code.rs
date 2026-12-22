//! Python source that registers Databricks Feature Views with `fe.create_feature`.
//!
//! Input is the per-feature mapping that [`crate::databricks::feature_views`] produces
//! (`featlas.databricks.feature-views/v1`); this module only renders it, so the mapping rules
//! (which features a Feature View computes exactly, and why the others do not) stay in one
//! place. It lives outside `databricks.rs` so that changing how code is printed does not
//! invalidate the live-run pin on the lowering source (see `databricks_caps.rs`).
//!
//! The generated module defines `create_features(fe=None, catalog=..., schema=...)` and does
//! nothing on import: calling it creates Unity Catalog objects, so it is run only with
//! authorization. Features that do not map are listed in a comment with their reasons; they stay
//! on the Unity Catalog feature table that featlas publishes. This output has not been run
//! against a live workspace (FE Atlas issue #7).

use serde_json::{json, Value};
use std::collections::BTreeSet;

/// Live run that observed what each Feature View aggregation returns over an empty window.
pub const EMPTY_WINDOW_EVIDENCE: &str = "platform run 42993010899 (Databricks Free Edition)";

/// Whether a Feature View with `operator` returns the spec's declared empty-window value
/// `empty` (`{"spec": "value", "value": v}`, `{"spec": "null"}` or `{"spec": "error"}`), as
/// observed live: an empty window gave Count = 0 and Sum, Avg, Max, Last = null. Anything else
/// (another declared value, an error policy, or an operator never observed empty: Min, First) is
/// not proven, and the reason is returned.
pub fn empty_window_matches(operator: &str, empty: &Value) -> Result<(), String> {
    let spec = empty["spec"].as_str().unwrap_or("?");
    let observed = match operator {
        "Count" => json!({"spec": "value", "value": 0}),
        "Sum" | "Avg" | "Max" | "Last" => json!({"spec": "null"}),
        _ => return Err(format!("{operator} over an empty window was not observed live, so its value there is unproven; the spec declares empty = {}", describe(empty))),
    };
    let same = match spec {
        "value" => {
            observed["spec"] == "value"
                && empty["value"].as_f64().is_some()
                && empty["value"].as_f64() == observed["value"].as_f64()
        }
        "null" => observed["spec"] == "null",
        _ => false,
    };
    if same {
        Ok(())
    } else {
        Err(format!("empty window: the spec declares {} but a {operator} Feature View returns {} for an empty window ({EMPTY_WINDOW_EVIDENCE})", describe(empty), describe(&observed)))
    }
}

fn describe(empty: &Value) -> String {
    match empty["spec"].as_str() {
        Some("value") => format!("the value {}", empty["value"]),
        Some("null") => "null".into(),
        Some("error") => "an error".into(),
        _ => "an unknown policy".into(),
    }
}

/// Keep on Feature Views only the features whose empty-window value is proven to match the spec
/// ([`empty_window_matches`]); move the others back to the Unity Catalog feature table with the
/// reason. Applied to the adapter's mapping before any code is generated from it, so
/// `create_features.py` and training sets see the same decision.
pub fn restrict_to_proven_empty_windows(mapping: &mut Value) {
    for f in mapping["features"].as_array_mut().into_iter().flatten() {
        if f["api"] != "feature_views" {
            continue;
        }
        let op = f["definition"]["function"]["operator"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        match empty_window_matches(&op, &f["definition"]["empty_window"]) {
            Ok(()) => {
                if let Some(a) = f["assumptions"].as_array_mut() {
                    a.retain(|x| {
                        !x.as_str()
                            .is_some_and(|t| t.contains("compared live before relying on it"))
                    });
                    a.push(json!(format!("Empty window: the Feature View returns the spec's declared value, observed live in {EMPTY_WINDOW_EVIDENCE}.")));
                }
            }
            Err(reason) => {
                f["api"] = json!("uc_feature_tables");
                f["definition"] = Value::Null;
                if let Some(r) = f["reasons"].as_array_mut() {
                    r.push(json!(reason));
                }
            }
        }
    }
}

fn py(s: &str) -> String {
    serde_json::to_string(s).expect("string serialises")
}

fn opt(v: &Value) -> String {
    v.as_str().map(py).unwrap_or_else(|| "None".into())
}

/// Render `create_features.py` for one feature set's Feature View mapping.
/// `catalog`/`schema` are the defaults where the features are registered.
pub fn render(mapping: &Value, catalog: &str, schema: &str) -> Result<String, String> {
    let features = mapping["features"]
        .as_array()
        .ok_or("mapping has no features")?;
    let mapped: Vec<&Value> = features
        .iter()
        .filter(|f| f["api"] == "feature_views")
        .collect();
    let mut ops = BTreeSet::new();
    for f in &mapped {
        let op = f["definition"]["function"]["operator"]
            .as_str()
            .ok_or("mapped feature without an operator")?;
        if !matches!(
            op,
            "Count" | "Sum" | "Avg" | "Min" | "Max" | "First" | "Last"
        ) {
            return Err(format!("unsupported Feature View operator {op}"));
        }
        ops.insert(op);
    }
    let mut out = String::new();
    out.push_str(&format!(
        "# Generated by {} from plan {}. Do not edit: regenerate from the spec.\n",
        mapping["generator"].as_str().unwrap_or("featlas"),
        mapping["plan_digest"].as_str().unwrap_or("?")
    ));
    out.push_str(&format!(
        "# Databricks Feature Views for feature set {}@{}.\n",
        mapping["feature_set"].as_str().unwrap_or("?"),
        mapping["feature_set_version"].as_str().unwrap_or("?")
    ));
    out.push_str("#\n# create_features() registers Feature Views in Unity Catalog (resource creation): run it only\n# with authorization. Importing this module does nothing. Each definition computes the same value\n# as the spec (checked by the adapter's mapping rules); see feature_views.json for the assumptions.\n");
    out.push_str("# Not represented by Feature Views: ");
    out.push_str(
        &mapping["not_represented"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_default(),
    );
    out.push_str(".\n\nfrom datetime import timedelta\n\nfrom databricks.feature_engineering import FeatureEngineeringClient\n");
    let mut imports = vec!["AggregationFunction", "DeltaTableSource", "RollingWindow"];
    imports.extend(ops.iter().copied());
    imports.sort();
    out.push_str(&format!(
        "from databricks.feature_engineering.entities import {}\n\n",
        imports.join(", ")
    ));
    out.push_str(&format!(
        "CATALOG = {}\nSCHEMA = {}\n\n\n",
        py(catalog),
        py(schema)
    ));
    out.push_str("def create_features(fe=None, catalog=CATALOG, schema=SCHEMA):\n");
    out.push_str(
        "    \"\"\"Register the Feature Views; returns {featlas feature id: Feature}.\"\"\"\n",
    );
    out.push_str("    fe = fe or FeatureEngineeringClient()\n    features = {}\n");
    for f in &mapped {
        let d = &f["definition"];
        let s = &d["source"];
        let entity: Vec<String> = d["entity"]
            .as_array()
            .ok_or("definition without entity")?
            .iter()
            .filter_map(Value::as_str)
            .map(py)
            .collect();
        let secs = d["time_window"]["window_duration_seconds"]
            .as_i64()
            .ok_or("definition without window")?;
        out.push_str(&format!(
            "    # {}@{} -> column {}\n",
            f["feature"].as_str().unwrap_or("?"),
            f["version"].as_str().unwrap_or("?"),
            f["column"].as_str().unwrap_or("?")
        ));
        out.push_str(&format!(
            "    features[{}] = fe.create_feature(\n",
            opt(&f["feature"])
        ));
        out.push_str(&format!(
            "        source=DeltaTableSource(catalog_name={}, schema_name={}, table_name={}, filter_condition={}),\n",
            opt(&s["catalog_name"]), opt(&s["schema_name"]), opt(&s["table_name"]), opt(&s["filter_condition"])
        ));
        out.push_str(&format!(
            "        function=AggregationFunction({}(input={}), RollingWindow(window_duration=timedelta(seconds={secs}))),\n",
            d["function"]["operator"].as_str().unwrap_or_default(),
            opt(&d["function"]["input"])
        ));
        out.push_str(&format!("        entity=[{}],\n", entity.join(", ")));
        out.push_str(&format!(
            "        timeseries_column={},\n",
            opt(&d["timeseries_column"])
        ));
        out.push_str(&format!(
            "        catalog_name=catalog,\n        schema_name=schema,\n        name={},\n    )\n",
            opt(&d["name"])
        ));
    }
    out.push_str("    return features\n");
    let unmapped: Vec<&Value> = features
        .iter()
        .filter(|f| f["api"] != "feature_views")
        .collect();
    if !unmapped.is_empty() {
        out.push_str("\n\n# Not generated as Feature Views (they stay on the Unity Catalog feature table):\n");
        for f in unmapped {
            out.push_str(&format!(
                "#   {}@{}:\n",
                f["feature"].as_str().unwrap_or("?"),
                f["version"].as_str().unwrap_or("?")
            ));
            for r in f["reasons"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                out.push_str(&format!("#     - {}\n", r.replace('\n', " ")));
            }
        }
    }
    Ok(out)
}
