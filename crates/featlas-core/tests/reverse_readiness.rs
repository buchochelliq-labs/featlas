//! Spec 0.3.0 fields must be fillable by reverse engineering: what cannot be recovered is
//! optional, and any object can record where it was imported from (`imported_from`).

use featlas_core::canon::logical_identities;
use featlas_core::emit::check_model;
use featlas_core::load::load_path;
use featlas_core::model::{Build, Confidence, ImportedFrom, Project};
use featlas_core::training::training_diagnostics;
use std::path::PathBuf;

fn example() -> Project {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/persisted_join/customer_orders.yaml");
    load_path(&path).unwrap().0.unwrap().project
}

fn imported(kind: &str, location: &str, confidence: Confidence) -> ImportedFrom {
    ImportedFrom {
        kind: kind.into(),
        location: location.into(),
        detail: None,
        tool: None,
        confidence,
        imported_at: None,
    }
}

#[test]
fn build_needs_only_a_tool() {
    let mut p = example();
    p.sources[0].build = Some(Build {
        tool: "unknown".into(),
        project: None,
        reference: None,
        depends_on: vec![],
    });
    let r = check_model(&p);
    assert!(r.passed(), "{:#?}", r.diagnostics);
}

#[test]
fn a_training_set_may_lack_labels_and_a_timestamp_with_a_warning() {
    let mut p = example();
    p.training_sets[0].spine.labels.clear();
    p.training_sets[0].spine.timestamp_column = None;
    let r = check_model(&p);
    assert!(r.passed(), "{:#?}", r.diagnostics);
    let d = training_diagnostics(&p);
    let w = d
        .iter()
        .find(|x| x.code == "TRAINING_SPINE_NO_TIMESTAMP")
        .unwrap_or_else(|| panic!("{d:#?}"));
    assert!(
        !w.is_error(),
        "a recovered training set without a timestamp is flagged, not rejected"
    );
}

#[test]
fn every_object_can_record_where_it_was_imported_from_without_changing_identities() {
    let p = example();
    let mut q = p.clone();
    q.sources[0].imported_from = Some(imported("table", "main.sales.orders", Confidence::High));
    q.entities[0].imported_from = Some(imported("table", "main.crm.customers", Confidence::Medium));
    q.relationships[0].imported_from = Some(imported(
        "script",
        "jobs/build_customer_orders.sql",
        Confidence::Low,
    ));
    q.features[0].imported_from = Some(ImportedFrom {
        kind: "feature_view".into(),
        location: "main.features.order_count_7d".into(),
        detail: Some("fe.create_feature in notebooks/features.py, cell 3".into()),
        tool: Some("databricks-feature-engineering".into()),
        confidence: Confidence::Unknown,
        imported_at: Some("2026-12-01T00:00:00Z".into()),
    });
    q.feature_sets[0].imported_from = Some(imported(
        "feature_table",
        "main.features.customer_order_features",
        Confidence::High,
    ));
    q.training_sets[0].imported_from =
        Some(imported("model", "models:/churn@prod", Confidence::Medium));
    let r = check_model(&q);
    assert!(r.passed(), "{:#?}", r.diagnostics);
    let (a, b) = (logical_identities(&p), logical_identities(&q));
    assert_eq!(
        (a.sources, a.features, a.feature_sets, a.entities),
        (b.sources, b.features, b.feature_sets, b.entities)
    );
}
