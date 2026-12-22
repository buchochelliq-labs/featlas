//! FE Atlas specification 0.3.0 and reading 0.2.0 documents.

mod examples;

use featlas_core::canon::logical_identities;
use featlas_core::emit::{check_model, to_yaml};
use featlas_core::load::{load_path, load_project};
use featlas_core::parse::Format;
use featlas_core::spec;

#[test]
fn every_0_2_0_example_reads_unchanged_and_upgrades_to_0_3_0_with_the_same_feature_identities() {
    for name in examples::EXAMPLES {
        let (loaded, report) = load_path(&examples::example(name)).unwrap();
        assert!(report.passed(), "{name}");
        let original = loaded.unwrap().project;
        assert_eq!(
            original.spec_version, "0.2.0",
            "reading keeps the declared version"
        );
        let mut upgraded = original.clone();
        assert!(spec::upgrade(&mut upgraded));
        assert!(!spec::upgrade(&mut upgraded), "upgrade is idempotent");
        let text = to_yaml(&upgraded);
        assert!(text.contains("spec_version: \"0.3.0\""), "{name}");
        let (again, report) = load_project(text.as_bytes(), Format::Yaml);
        assert!(report.passed(), "{name}: {:#?}", report.diagnostics);
        let again = again.unwrap().project;
        let (a, b) = (logical_identities(&original), logical_identities(&again));
        assert_eq!(
            a.features, b.features,
            "{name}: feature identities must not depend on the spec version"
        );
        assert_eq!(a.sources, b.sources, "{name}");
        assert_eq!(a.feature_sets, b.feature_sets, "{name}");
        // Deliberate (owner decision): the project digest includes spec_version.
        assert_ne!(a.logical_project, b.logical_project, "{name}: an upgraded document is a different document");
    }
}

#[test]
fn unsupported_versions_are_rejected_with_a_located_diagnostic() {
    let text = std::fs::read_to_string(examples::example("00_minimal_template.yaml")).unwrap();
    let text = text.replacen("spec_version: 0.2.0", "spec_version: 9.9.9", 1);
    let (loaded, report) = load_project(text.as_bytes(), Format::Yaml);
    assert!(loaded.is_none());
    let d = report
        .diagnostics
        .iter()
        .find(|d| d.code == "SPEC_VERSION_UNSUPPORTED")
        .expect("diagnostic");
    assert_eq!(d.path, "/spec_version");
    assert!(d.location.is_some() && d.message.contains("0.3.0"));
}

#[test]
fn the_0_3_0_additions_are_rejected_in_a_document_that_declares_0_2_0() {
    let (loaded, _) = load_path(&examples::example("01_fault_count.yaml")).unwrap();
    let mut p = loaded.unwrap().project;
    p.sources[0].build = Some(featlas_core::model::Build {
        tool: "make".into(),
        project: None,
        reference: Some("registry".into()),
        depends_on: vec![],
    });
    let report = check_model(&p);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "SCHEMA_INVALID" && d.path == "/sources/0"),
        "{:#?}",
        report.diagnostics
    );
    spec::upgrade(&mut p);
    assert!(check_model(&p).passed());
}

#[test]
fn the_0_3_0_example_round_trips() {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/persisted_join/customer_orders.yaml");
    let (loaded, report) = load_path(&path).unwrap();
    assert!(report.passed(), "{:#?}", report.diagnostics);
    let p = loaded.unwrap().project;
    assert_eq!(p.spec_version, spec::CURRENT);
    let (again, report) = load_project(to_yaml(&p).as_bytes(), Format::Yaml);
    assert!(report.passed(), "{:#?}", report.diagnostics);
    assert_eq!(again.unwrap().project, p);
}
