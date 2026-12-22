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
