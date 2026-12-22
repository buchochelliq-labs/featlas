//! Library round trip for tools that build documents from their own model (for example
//! Metaforge): load -> typed `Project` -> write YAML/JSON -> load again must give the same
//! model, the same logical identities and a passing validation report.

mod examples;

use featlas_core::canon::logical_identities;
use featlas_core::emit::{check_model, to_json, to_yaml};
use featlas_core::load::{load_path, load_project};
use featlas_core::parse::Format;

#[test]
fn every_example_round_trips_through_yaml_and_json_without_loss() {
    for name in examples::EXAMPLES {
        let (loaded, report) = load_path(&examples::example(name)).unwrap();
        assert!(report.passed(), "{name}");
        let original = loaded.unwrap().project;
        for (format, text) in [
            (Format::Yaml, to_yaml(&original)),
            (Format::Json, to_json(&original)),
        ] {
            let (again, report) = load_project(text.as_bytes(), format);
            assert!(
                report.passed(),
                "{name} {format:?}: {:#?}\n{text}",
                report.diagnostics
            );
            let again = again.unwrap().project;
            assert_eq!(again, original, "{name} {format:?}: model changed");
            assert_eq!(
                serde_json::to_value(logical_identities(&again)).unwrap(),
                serde_json::to_value(logical_identities(&original)).unwrap(),
                "{name} {format:?}: logical identities changed"
            );
            // Writing is deterministic: a second pass gives identical text.
            let text2 = if format == Format::Yaml {
                to_yaml(&again)
            } else {
                to_json(&again)
            };
            assert_eq!(text, text2, "{name} {format:?}: output not stable");
        }
    }
}

#[test]
fn strings_that_yaml_would_misread_are_quoted() {
    let (loaded, _) = load_path(&examples::example("01_fault_count.yaml")).unwrap();
    let mut p = loaded.unwrap().project;
    let tricky = [
        "yes",
        "No",
        "null",
        "~",
        "true",
        "1.0",
        "0x1F",
        "12:30",
        "2026-01-01",
        "-",
        "- item",
        "a: b",
        "a #b",
        "#x",
        " lead",
        "trail ",
        "multi\nline",
        "quote\"d",
        "back\\slash",
        "[x]",
        "{y}",
        "&anchor",
        "*alias",
        "!tag",
        "%dir",
        "@at",
        "`tick`",
        "'single'",
        "|",
        ">",
        "?q",
        "tab\tchar",
        "ünïcode",
        "<<",
    ];
    p.metadata.tags = tricky.iter().map(|s| s.to_string()).collect();
    p.metadata.description = "Line one.\nLine two: with colon # and hash".into();
    let text = to_yaml(&p);
    let (again, report) = load_project(text.as_bytes(), Format::Yaml);
    assert!(report.passed(), "{:#?}\n{text}", report.diagnostics);
    assert_eq!(again.unwrap().project, p);
}

#[test]
fn check_model_reports_structured_errors_with_paths_and_locations() {
    let (loaded, _) = load_path(&examples::example("01_fault_count.yaml")).unwrap();
    let mut p = loaded.unwrap().project;
    let bad = p.features[0].entity.clone() + "_missing";
    p.features[0].entity = bad;
    let report = check_model(&p);
    assert!(!report.passed());
    let d = report
        .diagnostics
        .iter()
        .find(|d| d.is_error() && d.path.starts_with("/features/0"))
        .unwrap_or_else(|| panic!("{:#?}", report.diagnostics));
    assert!(!d.code.is_empty() && !d.rule.is_empty() && !d.message.is_empty());
    assert!(d.location.is_some(), "{d:?}");
    // Diagnostics are plain data: they serialise and deserialise for an editor's problem list.
    let json = serde_json::to_string(d).unwrap();
    let back: featlas_core::diag::Diagnostic = serde_json::from_str(&json).unwrap();
    assert_eq!(&back, d);
}
