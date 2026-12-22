//! Lifecycle and tags (FE Atlas spec 0.3.0) on features, feature sets and training sets.

use featlas_core::canon::logical_identities;
use featlas_core::emit::check_model;
use featlas_core::load::load_path;
use featlas_core::model::{Lifecycle, LifecycleStatus, Project, VersionRef};
use std::path::PathBuf;

fn example() -> Project {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/persisted_join/customer_orders.yaml");
    load_path(&path).unwrap().0.unwrap().project
}

fn status(s: LifecycleStatus, replaced_by: Option<(&str, &str)>) -> Option<Lifecycle> {
    Some(Lifecycle {
        status: s,
        replaced_by: replaced_by.map(|(id, v)| VersionRef {
            id: id.into(),
            version: v.into(),
        }),
        since: Some("2026-12-01T00:00:00Z".into()),
        note: Some("Use the 30-day version.".into()),
    })
}

#[test]
fn lifecycle_and_tags_are_metadata() {
    let p = example();
    let mut q = p.clone();
    q.features[0].tags = vec!["orders".into(), "counts".into()];
    q.features[0].lifecycle = status(LifecycleStatus::Active, None);
    q.feature_sets[0].tags = vec!["customer".into()];
    q.training_sets[0].lifecycle = status(LifecycleStatus::Active, None);
    let r = check_model(&q);
    assert!(r.passed(), "{:#?}", r.diagnostics);
    let (a, b) = (logical_identities(&p), logical_identities(&q));
    assert_eq!((a.features, a.feature_sets), (b.features, b.feature_sets));
}

#[test]
fn using_a_deprecated_feature_warns_and_names_the_replacement() {
    let mut p = example();
    p.features[0].lifecycle = status(
        LifecycleStatus::Deprecated,
        Some(("customer.order_amount_7d", "1.0.0")),
    );
    let r = check_model(&p);
    assert!(r.passed(), "deprecation is a warning: {:#?}", r.diagnostics);
    let w: Vec<_> = r
        .diagnostics
        .iter()
        .filter(|d| d.code == "LIFECYCLE_DEPRECATED_IN_USE")
        .collect();
    assert!(
        w.len() >= 2,
        "used by the feature set and the training set: {w:#?}"
    );
    assert!(w
        .iter()
        .all(|d| !d.is_error() && d.message.contains("customer.order_amount_7d")));
}

#[test]
fn using_a_retired_feature_is_an_error() {
    let mut p = example();
    p.features[0].lifecycle = status(LifecycleStatus::Retired, None);
    let r = check_model(&p);
    assert!(!r.passed());
    let paths: Vec<&str> = r
        .diagnostics
        .iter()
        .filter(|d| d.code == "LIFECYCLE_RETIRED_IN_USE")
        .map(|d| d.path.as_str())
        .collect();
    assert!(
        paths
            .iter()
            .any(|p| p.starts_with("/feature_sets/0/features/"))
            && paths
                .iter()
                .any(|p| p.starts_with("/training_sets/0/features/")),
        "{paths:?}"
    );
}

#[test]
fn a_replacement_must_exist_and_not_be_itself() {
    let mut p = example();
    p.features[0].lifecycle = status(
        LifecycleStatus::Deprecated,
        Some(("customer.nope", "1.0.0")),
    );
    let id = p.features[1].id.clone();
    p.features[1].lifecycle = status(LifecycleStatus::Deprecated, Some((&id, "1.0.0")));
    p.feature_sets[0].lifecycle = status(LifecycleStatus::Deprecated, Some(("other_set", "1.0.0")));
    let r = check_model(&p);
    let codes: Vec<(&str, &str)> = r
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(|d| (d.code.as_str(), d.path.as_str()))
        .collect();
    for want in [
        (
            "LIFECYCLE_UNKNOWN_REPLACEMENT",
            "/features/0/lifecycle/replaced_by",
        ),
        (
            "LIFECYCLE_UNKNOWN_REPLACEMENT",
            "/features/1/lifecycle/replaced_by",
        ),
        (
            "LIFECYCLE_UNKNOWN_REPLACEMENT",
            "/feature_sets/0/lifecycle/replaced_by",
        ),
    ] {
        assert!(codes.contains(&want), "missing {want:?} in {codes:#?}");
    }
}

#[test]
fn a_retired_feature_set_cannot_be_published() {
    let mut p = example();
    p.feature_sets[0].lifecycle = status(LifecycleStatus::Retired, None);
    let r = check_model(&p);
    assert!(
        r.diagnostics
            .iter()
            .any(|d| d.code == "LIFECYCLE_RETIRED_IN_USE" && d.path.starts_with("/deployments/0")),
        "{:#?}",
        r.diagnostics
    );
}
