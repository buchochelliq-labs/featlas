//! Training sets (FE Atlas spec 0.3.0): structure and label leakage.

use featlas_core::load::{load_path, load_project};
use featlas_core::model::{FeatureRef, Input, Origin, Project, SourceColumnRef};
use featlas_core::parse::Format;
use featlas_core::training::training_diagnostics;
use std::path::PathBuf;

fn path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/persisted_join/customer_orders.yaml")
}

fn example() -> Project {
    load_path(&path()).unwrap().0.unwrap().project
}

fn codes(p: &Project) -> Vec<String> {
    training_diagnostics(p)
        .into_iter()
        .map(|d| format!("{} {}", d.code, d.path))
        .collect()
}

#[test]
fn the_example_training_set_is_valid() {
    let p = example();
    assert_eq!(p.training_sets.len(), 1);
    assert!(codes(&p).is_empty(), "{:?}", codes(&p));
}

#[test]
fn structural_errors_are_reported_with_paths() {
    let mut p = example();
    let ts = &mut p.training_sets[0];
    ts.spine.timestamp_column = Some("label_known_at_typo".into());
    ts.spine.labels.push("customer_id".into());
    ts.spine.entity_keys[0].entity_key = "cust".into();
    ts.features.push(FeatureRef {
        feature: "customer.nope".into(),
        version: "1.0.0".into(),
    });
    ts.features.push(ts.features[0].clone());
    let c = codes(&p);
    for want in [
        "TRAINING_SPINE_UNKNOWN_COLUMN /training_sets/0/spine/timestamp_column",
        "TRAINING_LABEL_OVERLAP /training_sets/0/spine/labels/1",
        "TRAINING_SPINE_KEYS /training_sets/0/spine/entity_keys/0/entity_key",
        "TRAINING_SPINE_KEYS /training_sets/0/spine/entity_keys",
        "TRAINING_UNKNOWN_FEATURE /training_sets/0/features/5",
        "TRAINING_DUPLICATE_FEATURE /training_sets/0/features/6",
    ] {
        assert!(c.iter().any(|x| x == want), "missing {want} in {c:#?}");
    }
}

#[test]
fn the_spine_timestamp_must_be_a_timestamp() {
    let mut p = example();
    p.training_sets[0].spine.timestamp_column = Some("churned".into());
    p.training_sets[0].spine.labels = vec!["label_known_at".into()];
    assert!(
        codes(&p)
            .iter()
            .any(|x| x.starts_with("TRAINING_SPINE_TIMESTAMP_TYPE")),
        "{:?}",
        codes(&p)
    );
}

#[test]
fn a_feature_that_reads_a_label_directly_is_leakage() {
    let mut p = example();
    let f = p
        .features
        .iter_mut()
        .find(|f| f.id == "customer.order_count_7d")
        .unwrap();
    f.inputs.push(Input {
        alias: "labels".into(),
        source: "churn_labels".into(),
        columns: vec!["churned".into()],
    });
    let d = training_diagnostics(&p);
    let leak = d
        .iter()
        .find(|x| x.code == "TRAINING_LABEL_AS_FEATURE")
        .unwrap_or_else(|| panic!("{d:#?}"));
    assert!(leak.is_error() && leak.message.contains("customer.order_count_7d"));
}

#[test]
fn a_feature_that_reads_a_label_through_a_persisted_table_is_leakage() {
    let mut p = example();
    // customer_orders.amount now claims to come from the label column.
    let co = p
        .sources
        .iter_mut()
        .find(|s| s.id == "customer_orders")
        .unwrap();
    co.lineage.upstream_columns[3].origin =
        Origin::Column(SourceColumnRef::copy("churn_labels", "churned"));
    let d = training_diagnostics(&p);
    assert!(
        d.iter().any(|x| x.code == "TRAINING_LABEL_AS_FEATURE"
            && x.message.contains("customer_orders.amount")),
        "{d:#?}"
    );
}

#[test]
fn a_feature_that_is_not_as_of_the_row_time_is_leakage() {
    let mut p = example();
    p.features[0].time.availability.cutoff = "latest".into();
    let d = training_diagnostics(&p);
    assert!(
        d.iter()
            .any(|x| x.code == "TRAINING_FEATURE_NOT_POINT_IN_TIME" && x.is_error()),
        "{d:#?}"
    );
}

#[test]
fn a_training_set_with_a_label_feature_fails_validation_of_the_document() {
    let text = std::fs::read_to_string(path()).unwrap();
    // Make the first feature read the label column of the spine source.
    let text = text.replacen("  inputs:\n  - alias: customer_orders\n    source: customer_orders\n", "  inputs:\n  - alias: labels\n    source: churn_labels\n    columns:\n    - churned\n  - alias: customer_orders\n    source: customer_orders\n", 1);
    let (_, report) = load_project(text.as_bytes(), Format::Yaml);
    assert!(!report.passed());
    let d = report
        .diagnostics
        .iter()
        .find(|d| d.code == "TRAINING_LABEL_AS_FEATURE")
        .unwrap_or_else(|| panic!("{:#?}", report.diagnostics));
    assert!(d.location.is_some());
}

/// The spine's label column comes from an upstream column (`origin: {source, column}`).
fn label_from(source: &str, column: &str) -> Project {
    let mut p = example();
    let spine = p
        .sources
        .iter_mut()
        .find(|s| s.id == "churn_labels")
        .unwrap();
    let u = spine
        .lineage
        .upstream_columns
        .iter_mut()
        .find(|u| u.column == "churned")
        .unwrap();
    u.origin = Origin::Column(SourceColumnRef::copy(source, column));
    p
}

#[test]
fn a_feature_reading_the_column_a_label_comes_from_is_leakage() {
    // Label churned is a copy of customer_orders.amount, which order_amount_7d reads.
    let d = training_diagnostics(&label_from("customer_orders", "amount"));
    let leak = d
        .iter()
        .find(|x| x.code == "TRAINING_LABEL_AS_FEATURE")
        .unwrap_or_else(|| panic!("{d:#?}"));
    assert!(
        leak.is_error() && leak.message.contains("customer_orders.amount"),
        "{leak:?}"
    );
}

#[test]
fn a_feature_reading_a_sibling_copy_of_a_labels_origin_is_leakage() {
    // Label churned is a copy of orders.amount; customer_orders.amount is another copy of it.
    let d = training_diagnostics(&label_from("orders", "amount"));
    let leak = d
        .iter()
        .find(|x| x.code == "TRAINING_LABEL_AS_FEATURE")
        .unwrap_or_else(|| panic!("{d:#?}"));
    assert!(leak.message.contains("orders.amount"), "{leak:?}");
}

#[test]
fn a_label_from_an_unrelated_column_is_not_leakage() {
    let d = training_diagnostics(&label_from("customers", "segment"));
    // customer_segment (a copy of customers.segment) is read only by business_amount_7d's filter.
    let leaks: Vec<_> = d
        .iter()
        .filter(|x| x.code == "TRAINING_LABEL_AS_FEATURE")
        .collect();
    assert!(
        leaks.iter().all(|x| x.message.contains("customer_segment")),
        "{leaks:#?}"
    );
    // customers.registered_at is only the population time, which no feature input reads.
    let d = training_diagnostics(&label_from("customers", "registered_at"));
    assert!(
        !d.iter().any(|x| x.code == "TRAINING_LABEL_AS_FEATURE"),
        "{d:#?}"
    );
}

#[test]
fn a_label_computed_from_a_column_is_not_a_copy_and_not_leakage() {
    use featlas_core::model::Derivation;
    // churned is computed from customer_orders.amount (e.g. future spend), not copied from it.
    let mut p = label_from("customer_orders", "amount");
    let spine = p
        .sources
        .iter_mut()
        .find(|s| s.id == "churn_labels")
        .unwrap();
    let u = spine
        .lineage
        .upstream_columns
        .iter_mut()
        .find(|u| u.column == "churned")
        .unwrap();
    if let Origin::Column(r) = &mut u.origin {
        r.derivation = Derivation::Computed;
    }
    let d = training_diagnostics(&p);
    assert!(
        !d.iter().any(|x| x.code == "TRAINING_LABEL_AS_FEATURE"),
        "{d:#?}"
    );
    // Lineage still records the upstream column.
    let l = featlas_core::lineage::source_lineage(&p, ["churn_labels"]);
    assert!(l.sources[0]
        .upstream_sources
        .contains(&"customer_orders".to_string()));
}
