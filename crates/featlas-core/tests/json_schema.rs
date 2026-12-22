//! The published JSON Schema `spec/fe-atlas-0.3.0/schema.json`:
//! * is a valid Draft 2020-12 schema and is the one the core embeds;
//! * every example validates against it (0.3.0 examples as they are, 0.2.0 examples after their
//!   version is upgraded, since 0.3.0 is a superset);
//! * names exactly the fields of the Rust model types (compared with the schema `schemars`
//!   generates from them), so the schema and the types cannot drift apart silently.

mod examples;

use serde_json::Value;
use std::collections::BTreeSet;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn published() -> Value {
    serde_json::from_str(
        &std::fs::read_to_string(root().join("spec/fe-atlas-0.3.0/schema.json")).unwrap(),
    )
    .unwrap()
}

fn yaml_value(path: &std::path::Path) -> Value {
    let bytes = std::fs::read(path).unwrap();
    featlas_core::parse::parse_bytes(&bytes, featlas_core::parse::Format::Yaml)
        .unwrap()
        .value
}

#[test]
fn published_schema_is_valid_and_embedded() {
    let s = published();
    jsonschema::meta::validate(&s).unwrap();
    assert_eq!(s["$schema"], "https://json-schema.org/draft/2020-12/schema");
    assert_eq!(
        s,
        serde_json::from_str::<Value>(featlas_core::schema::SCHEMA_0_3_0).unwrap()
    );
}

#[test]
fn every_example_validates_against_the_published_schema() {
    let validator = jsonschema::draft202012::new(&published()).unwrap();
    let mut files: Vec<PathBuf> = examples::EXAMPLES
        .iter()
        .map(|n| examples::example(n))
        .collect();
    files.push(root().join("examples/persisted_join/customer_orders.yaml"));
    for dir in [
        "projects",
        "projects/live",
        "projects/labels",
        "projects/quality",
    ] {
        for e in std::fs::read_dir(root().join(dir)).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "yaml") {
                files.push(p);
            }
        }
    }
    let mut checked = 0;
    for f in &files {
        let mut v = yaml_value(f);
        if v["spec_version"] == "0.2.0" {
            v["spec_version"] = "0.3.0".into();
        }
        let errors: Vec<String> = validator
            .iter_errors(&v)
            .map(|e| format!("{} {e}", e.instance_path()))
            .collect();
        assert!(errors.is_empty(), "{}: {errors:#?}", f.display());
        checked += 1;
    }
    assert!(checked >= 15, "{checked}");
}

/// Property-name paths reachable from a schema node; `open` collects paths below which any
/// structure is allowed (free-form JSON), where the two schemas are not compared.
fn walk(
    root: &Value,
    node: &Value,
    prefix: &str,
    stack: &mut Vec<String>,
    out: &mut BTreeSet<String>,
    open: &mut BTreeSet<String>,
) {
    let Some(obj) = node.as_object() else {
        if node == &Value::Bool(true) {
            open.insert(prefix.to_string());
        }
        return;
    };
    if let Some(r) = obj.get("$ref").and_then(Value::as_str) {
        let name = r.trim_start_matches("#/$defs/").to_string();
        if !stack.contains(&name) {
            stack.push(name.clone());
            walk(root, &root["$defs"][&name], prefix, stack, out, open);
            stack.pop();
        }
    }
    let structural = [
        "properties",
        "items",
        "additionalProperties",
        "oneOf",
        "anyOf",
        "allOf",
        "$ref",
        "type",
        "const",
        "enum",
        "pattern",
    ];
    if !obj.keys().any(|k| structural.contains(&k.as_str())) {
        open.insert(prefix.to_string());
    }
    if obj.get("type").and_then(Value::as_str) == Some("object")
        && !obj.contains_key("properties")
        && !obj.contains_key("additionalProperties")
    {
        open.insert(prefix.to_string());
    }
    if let Some(props) = obj.get("properties").and_then(Value::as_object) {
        for (k, v) in props {
            let p = format!("{prefix}/{k}");
            out.insert(p.clone());
            walk(root, v, &p, stack, out, open);
        }
    }
    if let Some(items) = obj.get("items") {
        walk(root, items, &format!("{prefix}/[]"), stack, out, open);
    }
    match obj.get("additionalProperties") {
        Some(Value::Bool(true)) => {
            open.insert(prefix.to_string());
        }
        Some(v @ Value::Object(_)) => walk(root, v, &format!("{prefix}/*"), stack, out, open),
        _ => {}
    }
    for key in ["oneOf", "anyOf", "allOf"] {
        for v in obj.get(key).and_then(Value::as_array).into_iter().flatten() {
            walk(root, v, prefix, stack, out, open);
        }
    }
}

fn paths(schema: &Value) -> (BTreeSet<String>, BTreeSet<String>) {
    let (mut out, mut open) = (BTreeSet::new(), BTreeSet::new());
    walk(schema, schema, "", &mut Vec::new(), &mut out, &mut open);
    (out, open)
}

/// Paths named by one schema but not the other (free-form subtrees excluded).
fn field_differences(published: &Value) -> (Vec<String>, Vec<String>, usize) {
    let generated =
        serde_json::to_value(schemars::schema_for!(featlas_core::model::Project)).unwrap();
    let (ours, open_a) = paths(published);
    let (rust, open_b) = paths(&generated);
    let open: BTreeSet<&String> = open_a.iter().chain(&open_b).collect();
    let keep = |p: &&String| !open.iter().any(|o| p.starts_with(&format!("{o}/")));
    let ours: BTreeSet<&String> = ours.iter().filter(keep).collect();
    let rust: BTreeSet<&String> = rust.iter().filter(keep).collect();
    (
        ours.difference(&rust).map(|s| s.to_string()).collect(),
        rust.difference(&ours).map(|s| s.to_string()).collect(),
        ours.len(),
    )
}

#[test]
fn published_schema_names_the_same_fields_as_the_rust_types() {
    let (only_schema, only_rust, compared) = field_differences(&published());
    assert!(
        only_schema.is_empty() && only_rust.is_empty(),
        "only in schema.json: {only_schema:#?}\nonly in Rust types: {only_rust:#?}"
    );
    assert!(compared > 300, "compared {compared} paths");
}

#[test]
fn the_field_comparison_detects_drift() {
    let mut s = published();
    s["$defs"]["build"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("project");
    s["$defs"]["spine"]["properties"]["extra"] = serde_json::json!({"type": "string"});
    let (only_schema, only_rust, _) = field_differences(&s);
    assert!(
        only_rust.iter().any(|p| p.ends_with("/build/project")),
        "{only_rust:?}"
    );
    assert!(
        only_schema.iter().any(|p| p.ends_with("/spine/extra")),
        "{only_schema:?}"
    );
}
