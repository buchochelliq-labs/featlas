//! Draft features (FE Atlas spec 0.3.0): recovered features with an incomplete contract
//! validate loosely and record what is missing; planning and generation refuse them.

use featlas_core::emit::{check_model, to_yaml};
use featlas_core::load::{load_path, load_project};
use featlas_core::model::{Confidence, DraftFeature, ImportedFrom, NamedFeatureRef, Project};
use featlas_core::parse::Format;
use std::path::PathBuf;

fn example() -> Project {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/persisted_join/customer_orders.yaml");
    load_path(&path).unwrap().0.unwrap().project
}

fn draft() -> DraftFeature {
    let definition = serde_json::json!({
        "owner": "unknown",
        "inputs": [{"alias": "customer_orders", "source": "customer_orders", "columns": ["amount"]}],
        "transform": {"kind": "aggregate", "operation": "mean"}
    });
    DraftFeature {
        id: "customer.mean_order_amount_7d".into(),
        version: Some("1.0.0".into()),
        name: Some("Mean order amount".into()),
        description: None,
        entity: Some("customer".into()),
        missing: [
            "description",
            "output",
            "dependencies",
            "time.window",
            "lineage",
            "missingness",
            "quality",
            "history",
            "acceptance",
        ]
        .map(String::from)
        .to_vec(),
        definition: definition.as_object().cloned(),
        imported_from: Some(ImportedFrom {
            kind: "feature_view".into(),
            location: "main.features.mean_order_amount_7d".into(),
            detail: None,
            tool: None,
            confidence: Confidence::Low,
            imported_at: None,
        }),
        extensions: None,
    }
}

fn with_draft_in_feature_set() -> Project {
    let mut p = example();
    p.draft_features.push(draft());
    p.feature_sets[0].features.push(NamedFeatureRef {
        id: "customer.mean_order_amount_7d".into(),
        version: "1.0.0".into(),
    });
    // A recovered feature table already has the draft's column.
    let mut m = p.deployments[0].output_targets[0].feature_mapping[0].clone();
    m.feature = "customer.mean_order_amount_7d".into();
    m.column = "mean_order_amount_7d".into();
    m.state_column = "mean_order_amount_7d_state".into();
    p.deployments[0].output_targets[0].feature_mapping.push(m);
    p
}

#[test]
fn a_draft_validates_loosely_and_records_what_is_missing() {
    let p = with_draft_in_feature_set();
    let r = check_model(&p);
    assert!(r.passed(), "{:#?}", r.diagnostics);
    let info = r
        .diagnostics
        .iter()
        .find(|d| d.code == "DRAFT_FEATURE")
        .expect("draft reported");
    assert!(info.message.contains("time.window") && info.location.is_some());
    assert!(r
        .diagnostics
        .iter()
        .any(|d| d.code == "DRAFT_FEATURE_REFERENCED" && !d.is_error()));
    assert!(
        !r.diagnostics
            .iter()
            .any(|d| d.code == "DRAFT_MISSING_UNDECLARED"),
        "every absent field is listed"
    );
    // Round trip through YAML keeps the draft.
    let (again, _) = load_project(to_yaml(&p).as_bytes(), Format::Yaml);
    assert_eq!(again.unwrap().project, p);
}

#[test]
fn unlisted_gaps_and_id_clashes_are_reported() {
    let mut p = example();
    let mut d = draft();
    d.missing = vec!["time.window".into()];
    p.draft_features.push(d);
    let mut clash = draft();
    clash.id = p.features[0].id.clone();
    p.draft_features.push(clash);
    let r = check_model(&p);
    let undeclared = r
        .diagnostics
        .iter()
        .find(|d| d.code == "DRAFT_MISSING_UNDECLARED")
        .expect("undeclared gaps");
    assert!(undeclared.message.contains("missingness") && !undeclared.is_error());
    assert!(
        r.diagnostics
            .iter()
            .any(|d| d.code == "DUPLICATE_ID" && d.is_error() && d.path == "/draft_features/1/id"),
        "{:#?}",
        r.diagnostics
    );
}

#[test]
fn a_draft_with_nothing_listed_as_missing_is_not_a_draft() {
    let mut p = example();
    let mut d = draft();
    d.missing.clear();
    p.draft_features.push(d);
    assert!(check_model(&p)
        .diagnostics
        .iter()
        .any(|d| d.code == "SCHEMA_INVALID" && d.path.starts_with("/draft_features/0")));
}
