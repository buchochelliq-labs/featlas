//! Recovered objects (`featlas.recovered/v1`) and the drafter ported to the core.

use featlas_core::drafter::{decide, ident, logical_type, source, Report, SourceRequest};
use featlas_core::model::LogicalType;
use featlas_core::recovered::{json_schema, parse, RecoveredTable};
use serde_json::{json, Value};
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read_json(rel: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(root().join(rel)).unwrap()).unwrap()
}

#[test]
fn published_schema_is_the_generated_one_and_valid() {
    let published = read_json("spec/fe-atlas-0.3.0/recovered-objects.schema.json");
    assert_eq!(
        published,
        json_schema(),
        "regenerate spec/fe-atlas-0.3.0/recovered-objects.schema.json"
    );
    jsonschema::meta::validate(&published).unwrap();
}

#[test]
fn the_sql_extractors_output_parses() {
    let v = read_json("examples/reverse/generated/recovered.json");
    let r = parse(&v).unwrap_or_else(|d| panic!("{d:#?}"));
    assert_eq!(r.extractor.name, "featlas_reverse.sql");
    assert_eq!((r.tables.len(), r.queries.len()), (2, 1));
    assert!(r.queries[0].outputs.len() > 10);
    assert!(r.target.as_ref().unwrap().imported_from.is_some());
}

#[test]
fn malformed_recovered_objects_are_reported_with_paths() {
    let mut v = read_json("examples/reverse/generated/recovered.json");
    v["format"] = json!("something/v9");
    v["tables"][0]["surprise"] = json!(1);
    v["queries"][0]["outputs"][0]
        .as_object_mut()
        .unwrap()
        .remove("kind");
    let d = parse(&v).unwrap_err();
    let paths: Vec<&str> = d.iter().map(|x| x.path.as_str()).collect();
    assert!(paths.contains(&"/format"), "{paths:?}");
    assert!(
        paths.iter().any(|p| p.starts_with("/tables/0")),
        "{paths:?}"
    );
    assert!(
        paths.iter().any(|p| p.starts_with("/queries/0/outputs/0")),
        "{paths:?}"
    );
}

#[test]
fn ported_helpers_match_the_python_rules() {
    for (input, want) in [
        ("Orders", "orders"),
        ("main.sales.orders", "main_sales_orders"),
        ("  9 lives!", "x_9_lives"),
        ("a--b__c", "a_b__c"),
        ("é", "x_"),
    ] {
        assert_eq!(ident(input), want, "{input}");
    }
    for (t, want) in [
        ("BIGINT", Some(LogicalType::Integer)),
        ("decimal(18,0)", Some(LogicalType::Integer)),
        ("decimal(18, 2)", Some(LogicalType::Number)),
        ("decimal", Some(LogicalType::Number)),
        ("varchar(20)", Some(LogicalType::String)),
        ("timestamp_ntz", Some(LogicalType::Timestamp)),
        ("date", Some(LogicalType::Date)),
        ("boolean", Some(LogicalType::Boolean)),
        ("array<int>", None),
        ("map<string,int>", None),
    ] {
        assert_eq!(logical_type(t).ok(), want, "{t}");
    }
    let mut r = Report::default();
    let decisions = json!({"entity": {"id": "client"}});
    assert_eq!(
        decide(&decisions, "entity.id", json!("customer"), "why", &mut r),
        json!("client")
    );
    assert_eq!(
        decide(
            &decisions,
            "entity.tenant",
            json!(null),
            "no tenant",
            &mut r
        ),
        json!(null)
    );
    assert_eq!(
        r.assumptions,
        vec![json!({"decision": "entity.tenant", "value": null, "why": "no tenant"})]
    );
}

/// The Rust `source()` reproduces exactly the sources the Python drafter wrote before the port
/// (committed in examples/reverse/generated/customer_wide.spec.yaml).
#[test]
fn ported_source_drafting_reproduces_the_committed_python_draft() {
    let rec = parse(&read_json("examples/reverse/generated/recovered.json")).unwrap();
    let bytes =
        std::fs::read(root().join("examples/reverse/generated/customer_wide.spec.yaml")).unwrap();
    let doc = featlas_core::parse::parse_bytes(&bytes, featlas_core::parse::Format::Yaml)
        .unwrap()
        .value;
    let mut compared = 0;
    for s in doc["sources"].as_array().unwrap() {
        let table: RecoveredTable = rec
            .tables
            .iter()
            .find(|t| t.table == s["name"])
            .cloned()
            .expect("table");
        let req = SourceRequest {
            sid: s["id"].as_str().unwrap().into(),
            table,
            used: s["columns"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["name"].as_str().unwrap().to_string())
                .collect(),
            event_time: s["time"]["event_time"].as_str().unwrap().into(),
            available: s["time"]["available_time"].as_str().unwrap().into(),
            primary_key: s["primary_key"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c.as_str().unwrap().to_string())
                .collect(),
            earliest: s["retention"]["earliest_reproducible_at"]
                .as_str()
                .unwrap()
                .into(),
            owner: "featlas.reverse-engineering".into(),
        };
        assert_eq!(&source(&req).unwrap(), s, "{}", s["id"]);
        compared += 1;
    }
    assert_eq!(compared, 2);
}
