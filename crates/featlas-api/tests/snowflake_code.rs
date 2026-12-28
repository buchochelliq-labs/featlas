//! Snowflake output: what is mapped, and that everything else is left out with its reason.
//! The values are compared with the reference evaluator in `python/tests/test_snowflake_code.py`.

use featlas_core::parse::Format;
use serde_json::Value;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn code(path: &str, deployment: &str) -> Value {
    let doc = std::fs::read(root().join(path)).unwrap();
    featlas_api::snowflake_code(&doc, Format::Yaml, deployment).unwrap()["files"].clone()
}

fn mapping(files: &Value, set: &str) -> Value {
    serde_json::from_str(
        files[format!("snowflake/{set}/feature_views.json")]
            .as_str()
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn the_example_maps_whole() {
    let files = code(
        "examples/persisted_join/customer_orders.yaml",
        "customer_orders_databricks",
    );
    let m = mapping(&files, "customer_order_features");
    assert!(
        m["features"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["api"] == "feature_views"),
        "{m}"
    );
    assert_eq!(m["views"].as_array().unwrap().len(), 1);
    let join = files["snowflake/persisted_joins/customer_orders.sql"]
        .as_str()
        .unwrap();
    assert!(
        join.contains("FROM main.sales.orders AS b\nLEFT JOIN main.crm.customers AS j1"),
        "{join}"
    );
    let code = files["snowflake/customer_order_features/create_features.py"]
        .as_str()
        .unwrap();
    assert!(
        code.contains(
            "Feature.last_n(\"AMOUNT_KEPT\", \"7d\", n=1).alias(\"LAST_ORDER_AMOUNT_7D_LIST\")"
        ),
        "{code}"
    );
    let ts = files["snowflake/training_sets/churn_training.py"]
        .as_str()
        .unwrap();
    assert!(ts.contains("spine_timestamp_col=\"PREDICTION_AT\""), "{ts}");
}

/// Rows that arrive late or are corrected would give other values, so nothing is made of them.
#[test]
fn late_and_corrected_rows_are_refused_with_the_reason() {
    for (project, deployment) in [
        ("projects/01_fault_count.yaml", "fault_prod"),
        (
            "projects/02_historical_temperature.yaml",
            "temperature_prod",
        ),
        ("projects/03_commerce_ratio.yaml", "commerce_prod"),
        ("projects/05_lookup_and_recency.yaml", "lookup_prod"),
    ] {
        let files = code(project, deployment);
        for (name, text) in files.as_object().unwrap() {
            if !name.ends_with("feature_views.json") {
                continue;
            }
            let m: Value = serde_json::from_str(text.as_str().unwrap()).unwrap();
            for f in m["features"].as_array().unwrap() {
                assert_eq!(f["api"], "none", "{project}: {f}");
                assert!(
                    !f["reasons"].as_array().unwrap().is_empty(),
                    "{project}: {f}"
                );
            }
            let code = files[name.replace("feature_views.json", "create_features.py")]
                .as_str()
                .unwrap();
            assert!(
                !code.contains("FeatureView(") && code.contains("# Not generated"),
                "{code}"
            );
        }
    }
}

#[test]
fn an_unknown_deployment_is_an_error() {
    let doc = std::fs::read(root().join("examples/persisted_join/customer_orders.yaml")).unwrap();
    let e = featlas_api::snowflake_code(&doc, Format::Yaml, "nowhere")
        .err()
        .unwrap();
    assert_eq!(e.code, "UNKNOWN_DEPLOYMENT");
}

/// A feature table that is already built needs no binding for what it was built from.
#[test]
fn a_join_without_its_tables_is_reported_and_the_features_still_come() {
    let doc = std::fs::read(root().join("examples/persisted_join/customer_orders.yaml")).unwrap();
    let report = |files: &Value| -> Value {
        serde_json::from_str(files["snowflake/persisted_joins.json"].as_str().unwrap()).unwrap()
    };
    let whole = featlas_api::snowflake_code(&doc, Format::Yaml, "customer_orders_databricks")
        .unwrap()["files"]
        .clone();
    let j = report(&whole);
    assert_eq!(
        j["joins"][0]["file"], "snowflake/persisted_joins/customer_orders.sql",
        "{j}"
    );
    assert!(
        !j["joins"][0]["notes"].as_array().unwrap().is_empty(),
        "{j}"
    );

    let text = String::from_utf8(doc).unwrap();
    let start = text
        .rfind("  - source: orders\n    version: '1.0.0'\n    adapter:")
        .unwrap();
    let end = start + text[start..].find("  output_targets:").unwrap();
    let without = format!("{}{}", &text[..start], &text[end..]);
    let files = featlas_api::snowflake_code(
        without.as_bytes(),
        Format::Yaml,
        "customer_orders_databricks",
    )
    .unwrap()["files"]
        .clone();
    assert!(
        files["snowflake/customer_order_features/create_features.py"]
            .as_str()
            .unwrap()
            .contains("Feature.sum(")
    );
    assert!(files
        .get("snowflake/persisted_joins/customer_orders.sql")
        .is_none());
    let j = report(&files);
    assert!(
        j["joins"][0]["reasons"][0]
            .as_str()
            .unwrap()
            .contains("source orders has no binding"),
        "{j}"
    );
}
