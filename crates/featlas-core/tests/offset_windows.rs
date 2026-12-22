//! Offset windows (FE Atlas spec 0.3.x): `window.offset_seconds` shifts the event window back to
//! [as_of - offset - lookback, as_of - offset), for trend features ("the week before last").
//! Rows must still be available by as_of.

use featlas_core::canon::logical_identities;
use featlas_core::emit::check_model;
use featlas_core::fixtures::{run_suites, CaseStatus};
use featlas_core::load::load_path;
use featlas_core::model::Project;
use std::path::PathBuf;

fn example() -> Project {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/persisted_join/customer_orders.yaml");
    load_path(&path).unwrap().0.unwrap().project
}

/// order_amount_7d shifted back one day, with its characterization case updated by hand.
fn shifted() -> Project {
    let mut p = example();
    let f = p
        .features
        .iter_mut()
        .find(|f| f.id == "customer.order_amount_7d")
        .unwrap();
    f.time.window.offset_seconds = 86_400;
    f.history.required_seconds += 86_400;
    let case = p.acceptance_suites[0]
        .cases
        .iter_mut()
        .find(|c| c.feature.id == "customer.order_amount_7d" && c.id.contains("characterization"))
        .unwrap();
    // Window [2026-05-31T00:00Z, 2026-06-07T00:00Z) as of 2026-06-08T00:00Z:
    // c1: o1 (05-31T23:59:59, 500.0) + o2 (06-01T00:00, 10.0) + o3 (06-03T12:00, 40.0) = 550.0;
    //     o4 (06-07T23:00) is after the shifted window. c2: o6 (06-05T08:00, 7.25).
    let mut v = serde_json::to_value(&*case).unwrap();
    for row in v["expected"]["rows"].as_array_mut().unwrap() {
        row["value"] = match row["entity_keys"]["customer_id"].as_str().unwrap() {
            "c1" => serde_json::json!(550.0),
            _ => serde_json::json!(7.25),
        };
    }
    *case = serde_json::from_value(v).unwrap();
    p
}

#[test]
fn an_offset_window_computes_the_earlier_period() {
    let p = shifted();
    let r = check_model(&p);
    assert!(r.passed(), "{:#?}", r.diagnostics);
    let s = run_suites(&p, None, &Default::default(), false);
    let bad: Vec<_> = s
        .cases
        .iter()
        .filter(|c| c.status != CaseStatus::Passed)
        .collect();
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn history_must_cover_lookback_plus_offset() {
    let mut p = shifted();
    let f = p
        .features
        .iter_mut()
        .find(|f| f.id == "customer.order_amount_7d")
        .unwrap();
    f.history.required_seconds -= 86_400;
    let r = check_model(&p);
    assert!(
        r.diagnostics
            .iter()
            .any(|d| d.code == "HISTORY_WINDOW_MISMATCH" && d.message.contains("offset")),
        "{:#?}",
        r.diagnostics
    );
}

#[test]
fn offset_zero_is_omitted_and_an_offset_changes_the_feature_identity() {
    let p = example();
    let text = featlas_core::emit::to_yaml(&p);
    assert!(
        !text.contains("offset_seconds"),
        "the default is not written"
    );
    let q = shifted();
    let (a, b) = (logical_identities(&p), logical_identities(&q));
    assert_ne!(
        a.features["customer.order_amount_7d@1.0.0"],
        b.features["customer.order_amount_7d@1.0.0"]
    );
    assert_eq!(
        a.features["customer.order_count_7d@1.0.0"],
        b.features["customer.order_count_7d@1.0.0"]
    );
}

#[test]
fn a_negative_offset_would_read_the_future_and_is_rejected() {
    let mut p = example();
    p.features[0].time.window.offset_seconds = -60;
    assert!(!check_model(&p).passed());
}

#[test]
fn a_profile_supplied_offset_can_be_overridden_back_to_zero_and_survives_a_round_trip() {
    use featlas_core::emit::{to_value, to_yaml};
    use featlas_core::load::load_project;
    use featlas_core::parse::Format;
    let mut doc = to_value(&example());
    doc["profiles"] = serde_json::json!({"previous_day": {"applies_to": "features", "values": {"time": {"window": {"offset_seconds": 86400}}}}});
    for f in doc["features"].as_array_mut().unwrap() {
        f["profile"] = serde_json::json!("previous_day");
        // The object's own history wins over a profile, so it must cover lookback + offset.
        f["history"]["required_seconds"] = serde_json::json!(691200);
    }
    doc["features"][0]["time"]["window"]["offset_seconds"] = serde_json::json!(0);
    let (loaded, report) = load_project(
        serde_json::to_string(&doc).unwrap().as_bytes(),
        Format::Json,
    );
    assert!(report.passed(), "{:#?}", report.diagnostics);
    let p = loaded.unwrap().project;
    assert_eq!(
        (
            p.features[0].time.window.offset_seconds,
            p.features[1].time.window.offset_seconds
        ),
        (0, 86400)
    );
    let (again, report) = load_project(to_yaml(&p).as_bytes(), Format::Yaml);
    assert!(report.passed(), "{:#?}", report.diagnostics);
    assert_eq!(again.unwrap().project, p);
}
