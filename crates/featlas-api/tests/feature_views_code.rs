//! `generate` writes Python that registers Databricks Feature Views with
//! `fe.create_feature` for every feature the adapter maps exactly (FE Atlas issue #6), and lists
//! the features it does not map with their reasons.

use featlas_core::parse::Format;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn generate(path: &str, deployment: &str) -> serde_json::Value {
    let bytes = std::fs::read(root().join(path)).unwrap();
    featlas_api::generate(
        &bytes,
        Format::Yaml,
        deployment,
        Some("2026-01-01T00:00:00Z"),
    )
    .unwrap()
}

#[test]
fn persisted_join_example_generates_create_feature_calls() {
    let g = generate(
        "examples/persisted_join/customer_orders.yaml",
        "customer_orders_databricks",
    );
    let py = g["files"]["databricks/customer_order_features/create_features.py"]
        .as_str()
        .expect("create_features.py generated");
    assert_eq!(py.matches("fe.create_feature(").count(), 5, "{py}");
    for needle in [
        "from databricks.feature_engineering import FeatureEngineeringClient",
        "DeltaTableSource(catalog_name=\"main\", schema_name=\"features\", table_name=\"customer_orders\", filter_condition=\"(`customer_segment` = 'business')\")",
        "AggregationFunction(Sum(input=\"amount\"), RollingWindow(window_duration=timedelta(seconds=604800)))",
        "AggregationFunction(Count(input=\"order_id\"), RollingWindow(window_duration=timedelta(seconds=604800)))",
        "AggregationFunction(Last(input=\"amount\"), RollingWindow(window_duration=timedelta(seconds=604800)))",
        "entity=[\"customer_id\"]",
        "timeseries_column=\"ordered_at\"",
        "name=\"order_count_7d\"",
        "def create_features(",
    ] {
        assert!(py.contains(needle), "missing {needle}\n{py}");
    }
    // Nothing runs on import: the module only defines the function.
    assert!(!py.contains("__main__"), "{py}");
}

#[test]
fn unmapped_features_are_listed_with_reasons_not_dropped() {
    // The fault-count example's events become available after their event time, which
    // Feature Views cannot represent: no create_feature call, and the reason is in the file.
    let text = std::fs::read_to_string(root().join("projects/01_fault_count.yaml")).unwrap();
    let text = text.replace(
        "feature_api: uc_feature_tables",
        "feature_api: feature_views",
    );
    let g = featlas_api::generate(
        text.as_bytes(),
        Format::Yaml,
        "fault_prod",
        Some("2026-01-01T00:00:00Z"),
    )
    .unwrap();
    let (path, py) = g["files"]
        .as_object()
        .unwrap()
        .iter()
        .find(|(k, _)| k.ends_with("/create_features.py"))
        .expect("file generated");
    let py = py.as_str().unwrap();
    assert_eq!(py.matches("fe.create_feature(").count(), 0, "{path}\n{py}");
    assert!(
        py.contains("device.fault_count_7d") && py.contains("becomes available at"),
        "{py}"
    );
}

fn mapping_of(g: &serde_json::Value, feature: &str) -> serde_json::Value {
    let m = &g["feature_views"]["customer_order_features"]["features"];
    m.as_array()
        .unwrap()
        .iter()
        .find(|f| f["feature"] == feature)
        .cloned()
        .unwrap()
}

/// Only empty-window behaviour observed live (platform run 42993010899) may map to Feature Views:
/// Count -> 0, Sum/Max/Avg/Last -> null. Anything else stays on the feature table with a reason,
/// and a training set over it gets no code.
#[test]
fn feature_views_only_for_empty_window_behaviour_proven_live() {
    let text = std::fs::read_to_string(root().join("examples/persisted_join/customer_orders.yaml"))
        .unwrap();
    let gen = |t: &str| {
        featlas_api::generate(
            t.as_bytes(),
            Format::Yaml,
            "customer_orders_databricks",
            Some("2026-01-01T00:00:00Z"),
        )
        .unwrap()
    };
    // As declared: count -> 0, sums/max/last -> null: all five map.
    let g = gen(&text);
    for f in [
        "customer.order_count_7d",
        "customer.order_amount_7d",
        "customer.max_order_amount_7d",
        "customer.last_order_amount_7d",
    ] {
        assert_eq!(mapping_of(&g, f)["api"], "feature_views", "{f}");
    }
    // Count with empty value -1: a Feature View returns 0, so it must not map.
    let t = text.replacen(
        "      action: value\n      value: 0\n",
        "      action: value\n      value: -1\n",
        1,
    );
    assert_ne!(t, text);
    let g = gen(&t);
    let m = mapping_of(&g, "customer.order_count_7d");
    assert_eq!(m["api"], "uc_feature_tables", "{m}");
    assert!(m["reasons"].to_string().contains("empty window"), "{m}");
    let py = g["files"]["databricks/customer_order_features/create_features.py"]
        .as_str()
        .unwrap();
    assert_eq!(py.matches("fe.create_feature(").count(), 4, "{py}");
    assert!(
        g["files"]
            .get("databricks/training_sets/churn_training.py")
            .is_none(),
        "the training set is not exact any more"
    );
    let report = g["files"]["databricks/training_sets/churn_training.json"]
        .as_str()
        .unwrap();
    assert!(
        report.contains("customer.order_count_7d is not a Feature View"),
        "{report}"
    );
    // Max -> Min with an empty null: Min over an empty window was never observed live.
    let t = text.replacen("operation: max\n", "operation: min\n", 1);
    assert_ne!(t, text);
    let m = mapping_of(&gen(&t), "customer.max_order_amount_7d");
    assert_eq!(m["api"], "uc_feature_tables", "{m}");
    assert!(m["reasons"].to_string().contains("not observed"), "{m}");
}

#[test]
fn empty_window_policy_table() {
    use featlas_adapters::databricks_fv_code::empty_window_matches as ok;
    use serde_json::json;
    let value = |v: serde_json::Value| json!({"spec": "value", "value": v});
    let null = json!({"spec": "null"});
    let error = json!({"spec": "error"});
    assert!(ok("Count", &value(json!(0))).is_ok() && ok("Count", &value(json!(0.0))).is_ok());
    assert!(ok("Count", &null).is_err() && ok("Count", &value(json!(-1))).is_err());
    for op in ["Sum", "Avg", "Max", "Last"] {
        assert!(ok(op, &null).is_ok(), "{op}");
        assert!(
            ok(op, &value(json!(0))).is_err(),
            "{op}: a declared 0 is not what the Feature View returns"
        );
        assert!(
            ok(op, &error).is_err(),
            "{op}: an error policy cannot be honoured"
        );
    }
    for op in ["Min", "First"] {
        assert!(
            ok(op, &null).unwrap_err().contains("not observed live"),
            "{op}"
        );
    }
}
