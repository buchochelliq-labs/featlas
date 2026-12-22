//! Databricks output for the FE Atlas 0.3.0 objects of the persisted-join example: the
//! persisted-join SELECT in Databricks SQL and `fe.create_training_set` code; plus the
//! platform-neutral API calls (`upgrade`, `persisted_join_sql`).

use featlas_core::parse::Format;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn example() -> String {
    std::fs::read_to_string(root().join("examples/persisted_join/customer_orders.yaml")).unwrap()
}

fn generate(text: &str) -> serde_json::Value {
    featlas_api::generate(
        text.as_bytes(),
        Format::Yaml,
        "customer_orders_databricks",
        Some("2026-01-01T00:00:00Z"),
    )
    .unwrap()
}

#[test]
fn persisted_join_select_uses_the_bound_tables_and_databricks_quoting() {
    let g = generate(&example());
    let sql = g["files"]["databricks/persisted_joins/customer_orders.sql"]
        .as_str()
        .expect("join SQL");
    assert!(
        sql.contains("SELECT\n  b.`order_id` AS `order_id`,"),
        "{sql}"
    );
    assert!(sql.contains("  j1.`segment` AS `customer_segment`\nFROM `main`.`sales`.`orders` AS b\nLEFT JOIN `main`.`crm`.`customers` AS j1\n  ON b.`customer_id` = j1.`customer_id`\n"), "{sql}");
    let report: serde_json::Value = serde_json::from_str(
        g["files"]["databricks/persisted_joins.json"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(report["joins"][0]["reasons"], serde_json::json!([]));
}

#[test]
fn training_set_code_calls_create_training_set_over_the_feature_views() {
    let g = generate(&example());
    let py = g["files"]["databricks/training_sets/churn_training.py"]
        .as_str()
        .expect("training set code");
    for needle in [
        "SPINE_TABLE = \"`main`.`ml`.`churn_labels`\"",
        "F.col(\"customer_id\").alias(\"customer_id\"),",
        "F.col(\"prediction_at\").alias(\"ordered_at\"),",
        "LABEL = \"churned\"",
        "return fe.create_training_set(",
        "features=[features[f] for f in FEATURES],",
        "exclude_columns=[\"customer_id\", \"ordered_at\"],",
        "\"customer.business_amount_7d\"",
    ] {
        assert!(py.contains(needle), "missing {needle}\n{py}");
    }
}

#[test]
fn without_feature_views_the_training_set_gets_reasons_not_code() {
    let g = generate(&example().replace(
        "feature_api: feature_views",
        "feature_api: uc_feature_tables",
    ));
    assert!(g["files"]
        .get("databricks/training_sets/churn_training.py")
        .is_none());
    let report: serde_json::Value = serde_json::from_str(
        g["files"]["databricks/training_sets/churn_training.json"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let reasons = report["reasons"].as_array().unwrap();
    assert_eq!(reasons.len(), 5, "{reasons:?}");
    assert!(reasons[0]
        .as_str()
        .unwrap()
        .contains("feature_api: feature_views"));
}

#[test]
fn upgrade_and_plain_join_sql_are_in_the_api() {
    let old = std::fs::read(
        root().join("spec/feature-engineering-spec-v0.2.0/examples/01_fault_count.yaml"),
    )
    .unwrap();
    let up = featlas_api::upgrade(&old, Format::Yaml).unwrap();
    assert_eq!(
        (up["from"].as_str(), up["to"].as_str()),
        (Some("0.2.0"), Some("0.3.0"))
    );
    let doc = up["document"].as_str().unwrap();
    assert!(
        featlas_api::validate(doc.as_bytes(), Format::Yaml)["passed"] == true,
        "{doc}"
    );
    let j = featlas_api::persisted_join_sql(example().as_bytes(), Format::Yaml, "customer_orders")
        .unwrap();
    assert!(j["sql"].as_str().unwrap().contains("FROM \"orders\" AS b"));
    let e =
        featlas_api::persisted_join_sql(example().as_bytes(), Format::Yaml, "orders").unwrap_err();
    assert_eq!(e.code, "PERSISTED_JOIN_UNAVAILABLE");
}

#[test]
fn recovered_training_sets_without_a_label_or_timestamp() {
    // No label (for example a scoring spine): code with label=None.
    let g = generate(&example().replacen("    labels:\n    - churned\n", "", 1));
    let py = g["files"]["databricks/training_sets/churn_training.py"]
        .as_str()
        .expect("code without a label");
    assert!(
        py.contains("LABEL = None") && !py.contains("F.col(\"churned\")"),
        "{py}"
    );
    // No timestamp: not point in time, so no code, and the reason says why.
    let g = generate(&example().replacen("    timestamp_column: prediction_at\n", "", 1));
    assert!(g["files"]
        .get("databricks/training_sets/churn_training.py")
        .is_none());
    let report = g["files"]["databricks/training_sets/churn_training.json"]
        .as_str()
        .unwrap();
    assert!(report.contains("no timestamp column"), "{report}");
}
