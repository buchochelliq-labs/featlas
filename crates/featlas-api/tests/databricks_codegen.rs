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

const DRAFT: &str = "draft_features:\n- id: customer.mean_order_amount_7d\n  version: 1.0.0\n  entity: customer\n  missing:\n  - time.window\n  - missingness\n  definition:\n    transform:\n      kind: aggregate\n      operation: mean\n";

#[test]
fn planning_and_generation_refuse_drafts_with_a_clear_message() {
    // The feature set and the training set both list a draft feature.
    let text = example()
        .replacen("training_sets:\n", &format!("{DRAFT}training_sets:\n"), 1)
        .replacen("  features:\n  - id: customer.order_count_7d\n", "  features:\n  - id: customer.mean_order_amount_7d\n    version: 1.0.0\n  - id: customer.order_count_7d\n", 1)
        // A recovered feature table already has the draft's column.
        .replacen("    feature_mapping:\n", "    feature_mapping:\n    - feature: customer.mean_order_amount_7d\n      version: 1.0.0\n      column: mean_order_amount_7d\n      state_column: mean_order_amount_7d_state\n", 1);
    let v = featlas_api::validate(text.as_bytes(), Format::Yaml);
    assert!(v["passed"] == true, "drafts validate loosely: {v}");
    let e = featlas_api::generate(text.as_bytes(), Format::Yaml, "customer_orders_databricks", None).unwrap_err();
    assert_eq!(e.code, "PLANNING_FAILED");
    let d = e.detail.as_array().unwrap().iter().find(|d| d["code"] == "DRAFT_FEATURE_NOT_PLANNABLE").expect("refusal");
    let msg = d["message"].as_str().unwrap();
    assert!(msg.contains("customer.mean_order_amount_7d is a draft feature") && msg.contains("time.window"), "{msg}");
    let e = featlas_api::plan(text.as_bytes(), Format::Yaml, "customer_orders_databricks");
    assert!(e.is_err() || e.as_ref().unwrap()["plannable"] == false, "{e:?}");
}

#[test]
fn a_training_set_with_a_draft_gets_reasons_not_code() {
    let text = example().replacen("training_sets:\n", &format!("{DRAFT}training_sets:\n"), 1).replacen(
        "  features:\n  - feature: customer.order_count_7d\n",
        "  features:\n  - feature: customer.mean_order_amount_7d\n    version: 1.0.0\n  - feature: customer.order_count_7d\n",
        1,
    );
    let g = generate(&text);
    assert!(g["files"].get("databricks/training_sets/churn_training.py").is_none());
    let report = g["files"]["databricks/training_sets/churn_training.json"].as_str().unwrap();
    assert!(report.contains("is a draft feature"), "{report}");
}

#[test]
fn complete_draft_through_the_api() {
    // Turn order_count_7d into a draft (no examples) and complete it with its own definition.
    let p = featlas_core::load::load_project(example().as_bytes(), Format::Yaml).0.unwrap().project;
    let f = p.feature("customer.order_count_7d").unwrap().clone();
    let mut q = p.clone();
    q.features.retain(|x| x.id != f.id);
    for s in &mut q.acceptance_suites {
        s.cases.retain(|c| c.feature.id != f.id);
    }
    q.draft_features.push(serde_json::from_value(serde_json::json!({"id": f.id, "missing": ["time", "transform"]})).unwrap());
    let doc = featlas_core::emit::to_yaml(&q);
    let out = featlas_api::complete_draft(doc.as_bytes(), Format::Yaml, &serde_json::to_value(&f).unwrap()).unwrap();
    assert_eq!(out["passed"], true, "{out}");
    assert!(out["suite"].is_null(), "no examples, no suite");
    let e = featlas_api::complete_draft(out["document"].as_str().unwrap().as_bytes(), Format::Yaml, &serde_json::to_value(&f).unwrap()).unwrap_err();
    assert_eq!(e.code, "DRAFT_NOT_COMPLETED");
}

#[test]
fn databricks_refuses_offset_windows_until_they_are_lowered() {
    let text = example().replacen("      lookback_seconds: 604800\n", "      lookback_seconds: 604800\n      offset_seconds: 86400\n", 1);
    assert_ne!(text, example());
    let text = text.replacen("    required_seconds: 604800\n", "    required_seconds: 691200\n", 1);
    let e = featlas_api::generate(text.as_bytes(), Format::Yaml, "customer_orders_databricks", None).unwrap_err();
    assert_eq!(e.code, "PLANNING_FAILED", "{e:?}");
    assert!(e.detail.to_string().contains("core.window_offset"), "{}", e.detail);
}
