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
        examples: vec![],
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

use featlas_core::drafts::complete_draft;
use featlas_core::fixtures::{run_suites, CaseStatus};
use featlas_core::model::{DraftExample, ExampleRow};

/// Turn `customer.order_count_7d` back into a draft whose examples are the rows of its
/// characterization case, as an importer would recover them.
fn as_recovered_draft() -> (Project, featlas_core::model::Feature) {
    let mut p = example();
    let id = "customer.order_count_7d";
    let fi = p.features.iter().position(|f| f.id == id).unwrap();
    let feature = p.features.remove(fi);
    let suite = &mut p.acceptance_suites[0];
    let case = suite
        .cases
        .iter()
        .find(|c| c.feature.id == id && c.id.contains("characterization"))
        .cloned()
        .expect("case");
    suite.cases.retain(|c| c.feature.id != id);
    let case = serde_json::to_value(&case).unwrap();
    let examples = vec![DraftExample {
        description: None,
        as_of: case["as_of"].as_str().unwrap().into(),
        population_rows: vec![],
        source_rows: case["source_rows"].as_object().unwrap().clone(),
        coverage: None,
        expected: case["expected"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| ExampleRow {
                entity_keys: r["entity_keys"].as_object().unwrap().clone(),
                value: r["value"].clone(),
                state: None,
            })
            .collect(),
        imported_from: None,
    }];
    p.draft_features.push(DraftFeature {
        id: id.into(),
        version: Some("1.0.0".into()),
        name: None,
        description: None,
        entity: Some("customer".into()),
        missing: featlas_core::drafts::FEATURE_FIELDS
            .iter()
            .filter(|f| !["id", "version", "entity"].contains(f))
            .map(|f| f.to_string())
            .collect(),
        definition: None,
        examples,
        imported_from: None,
        extensions: None,
    });
    (p, feature)
}

#[test]
fn a_draft_carries_recovered_example_rows_and_still_validates() {
    let (p, _) = as_recovered_draft();
    let r = check_model(&p);
    assert!(r.passed(), "{:#?}", r.diagnostics);
    let (again, _) = load_project(to_yaml(&p).as_bytes(), Format::Yaml);
    assert_eq!(again.unwrap().project, p, "examples round-trip");
    let u = r
        .diagnostics
        .iter()
        .find(|d| d.code == "DRAFT_EXAMPLES_UNVERIFIED")
        .expect("marked unverified");
    assert!(u.path == "/draft_features/0/examples" && u.message.contains("1 unverified example"));
    // Examples are never executed while the feature is a draft.
    let s = run_suites(&p, None, &Default::default(), false);
    assert!(s
        .cases
        .iter()
        .all(|c| c.feature != "customer.order_count_7d"));
}

#[test]
fn bad_example_rows_are_warnings_with_paths() {
    let (mut p, _) = as_recovered_draft();
    let e = &mut p.draft_features[0].examples[0];
    e.as_of = "yesterday".into();
    e.source_rows
        .insert("nowhere".into(), serde_json::json!([]));
    e.source_rows["customer_orders"][0]
        .as_object_mut()
        .unwrap()
        .remove("amount");
    let r = check_model(&p);
    assert!(r.passed(), "loose: warnings only");
    for (code, path) in [
        ("DRAFT_EXAMPLE_TIME", "/draft_features/0/examples/0/as_of"),
        (
            "DRAFT_EXAMPLE_UNKNOWN_SOURCE",
            "/draft_features/0/examples/0/source_rows/nowhere",
        ),
        (
            "DRAFT_EXAMPLE_COLUMNS",
            "/draft_features/0/examples/0/source_rows/customer_orders/0",
        ),
    ] {
        let d = r
            .diagnostics
            .iter()
            .find(|d| d.code == code)
            .unwrap_or_else(|| panic!("{code}: {:#?}", r.diagnostics));
        assert!(d.path == path && !d.is_error(), "{d:?}");
    }
}

#[test]
fn completing_a_draft_turns_its_examples_into_passing_acceptance_cases() {
    let (mut p, feature) = as_recovered_draft();
    let suite = complete_draft(&mut p, feature)
        .unwrap()
        .expect("a suite from the examples");
    assert!(p.draft_features.is_empty() && p.feature("customer.order_count_7d").is_some());
    let r = check_model(&p);
    assert!(r.passed(), "{:#?}", r.diagnostics);
    let s = run_suites(&p, Some(&suite), &Default::default(), false);
    assert_eq!(s.cases.len(), 1);
    assert!(
        s.cases.iter().all(|c| c.status == CaseStatus::Passed),
        "{:#?}",
        s.cases
    );
    // Completing twice, or a feature that is not a draft, is refused.
    let f = p.feature("customer.order_count_7d").unwrap().clone();
    assert!(complete_draft(&mut p, f).is_err());
}
