//! Profiles (FE Atlas spec 0.3.0): named shared defaults that objects inherit, so a document
//! states only what differs. Loading expands them; writing compacts them again; identities do
//! not change.

use featlas_core::canon::logical_identities;
use featlas_core::emit::{to_value, to_yaml};
use featlas_core::fixtures::{run_suites, CaseStatus};
use featlas_core::load::{load_path, load_project};
use featlas_core::parse::Format;
use serde_json::{json, Map, Value};
use std::path::PathBuf;

fn path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/persisted_join/customer_orders.yaml")
}

/// What every object of a collection shares: equal values, and for maps the shared part of
/// each map (recursively).
fn common(items: &[Value], skip: &[&str]) -> Map<String, Value> {
    fn shared(maps: &[&Map<String, Value>]) -> Map<String, Value> {
        let mut out = Map::new();
        for (k, v) in maps[0] {
            let vals: Vec<&Value> = maps.iter().filter_map(|m| m.get(k)).collect();
            if vals.len() != maps.len() {
                continue;
            }
            if vals.iter().all(|x| *x == v) {
                out.insert(k.clone(), v.clone());
            } else if let Some(sub) = vals
                .iter()
                .map(|x| x.as_object())
                .collect::<Option<Vec<_>>>()
            {
                let inner = shared(&sub);
                if !inner.is_empty() {
                    out.insert(k.clone(), Value::Object(inner));
                }
            }
        }
        out
    }
    let maps: Vec<&Map<String, Value>> = items.iter().map(|i| i.as_object().unwrap()).collect();
    let mut out = shared(&maps);
    for k in skip {
        out.remove(*k);
    }
    out
}

/// The example rewritten with a profile for sources and one for features.
fn with_profiles() -> (Value, Value) {
    let (loaded, _) = load_path(&path()).unwrap();
    let full = to_value(&loaded.unwrap().project);
    let mut doc = full.clone();
    let mut profiles = Map::new();
    for (coll, name) in [
        ("sources", "standard_source"),
        ("features", "standard_feature"),
    ] {
        let items = doc[coll].as_array().unwrap().clone();
        let values = common(&items, &["id", "name", "description"]);
        assert!(
            values.len() >= 3,
            "{coll}: {:?}",
            values.keys().collect::<Vec<_>>()
        );
        for item in doc[coll].as_array_mut().unwrap() {
            let m = item.as_object_mut().unwrap();
            m.insert("profile".into(), json!(name));
        }
        profiles.insert(name.into(), json!({"applies_to": coll, "description": format!("Shared {coll} defaults."), "values": values}));
    }
    doc["profiles"] = Value::Object(profiles);
    // Written by FE Atlas: objects keep only what differs from their profile.
    featlas_core::profiles::compact(&mut doc);
    (full, doc)
}

#[test]
fn objects_inherit_their_profile_and_identities_do_not_change() {
    let (full, doc) = with_profiles();
    let text = serde_json::to_string(&doc).unwrap();
    let (loaded, report) = load_project(text.as_bytes(), Format::Json);
    assert!(report.passed(), "{:#?}", report.diagnostics);
    let p = loaded.unwrap().project;
    assert_eq!(p.features[0].profile.as_deref(), Some("standard_feature"));
    let original = load_path(&path()).unwrap().0.unwrap().project;
    let (a, b) = (logical_identities(&original), logical_identities(&p));
    assert_eq!(
        (a.features, a.sources, a.feature_sets),
        (b.features, b.sources, b.feature_sets)
    );
    let s = run_suites(&p, None, &Default::default(), false);
    assert!(s.cases.iter().all(|c| c.status == CaseStatus::Passed));
    // Expanded, every object has its full contract.
    let expanded = serde_json::to_value(&p.features).unwrap();
    assert_eq!(
        expanded[0]["missingness"],
        full["features"][0]["missingness"]
    );
}

#[test]
fn writing_compacts_back_to_the_profile_and_reads_the_same_model() {
    let (_, doc) = with_profiles();
    let p = load_project(
        serde_json::to_string(&doc).unwrap().as_bytes(),
        Format::Json,
    )
    .0
    .unwrap()
    .project;
    let compact = to_yaml(&p);
    let full = std::fs::read_to_string(path()).unwrap();
    let (c, f) = (compact.lines().count(), full.lines().count());
    println!("compact {c} lines vs full {f} lines");
    assert!(c < f, "compact {c} vs full {f} lines");
    // The sources and features (what profiles cover) shrink by at least a quarter (about 30% here:
    // per-object lists such as columns and inputs cannot be shared).
    let part = |t: &str| {
        let v = featlas_core::parse::parse_bytes(t.as_bytes(), Format::Yaml)
            .unwrap()
            .value;
        serde_json::to_string(&json!([v["sources"], v["features"]]))
            .unwrap()
            .len()
    };
    let (pc, pf) = (part(&compact), part(&full));
    println!("sources+features: {pc} vs {pf} bytes");
    assert!(pc * 4 < pf * 3, "at least 25% smaller: {pc} vs {pf}");
    let (again, report) = load_project(compact.as_bytes(), Format::Yaml);
    assert!(report.passed(), "{:#?}", report.diagnostics);
    assert_eq!(again.unwrap().project, p);
}

#[test]
fn unknown_or_mismatched_profiles_are_errors_with_paths() {
    let (_, mut doc) = with_profiles();
    doc["features"][0]["profile"] = json!("nope");
    doc["sources"][1]["profile"] = json!("standard_feature");
    let (loaded, report) = load_project(
        serde_json::to_string(&doc).unwrap().as_bytes(),
        Format::Json,
    );
    assert!(loaded.is_none());
    let c: Vec<(&str, &str)> = report
        .diagnostics
        .iter()
        .map(|d| (d.code.as_str(), d.path.as_str()))
        .collect();
    assert!(
        c.contains(&("PROFILE_UNKNOWN", "/features/0/profile")),
        "{c:#?}"
    );
    assert!(
        c.contains(&("PROFILE_WRONG_KIND", "/sources/1/profile")),
        "{c:#?}"
    );
}

#[test]
fn an_objects_own_fields_win_over_its_profile() {
    let (_, mut doc) = with_profiles();
    // The profile sets the sources' max lateness; one source overrides that one nested value.
    let shared =
        doc["profiles"]["standard_source"]["values"]["quality"]["max_lateness_seconds"].clone();
    assert!(shared.is_number(), "{}", doc["profiles"]["standard_source"]);
    doc["sources"][0]["quality"] = json!({"max_lateness_seconds": 60});
    let p = load_project(
        serde_json::to_string(&doc).unwrap().as_bytes(),
        Format::Json,
    )
    .0
    .unwrap()
    .project;
    assert_eq!(p.sources[0].quality.max_lateness_seconds, 60);
    assert_eq!(json!(p.sources[1].quality.max_lateness_seconds), shared);
    // The rest of the profile's quality map still applies to the overriding source.
    assert_eq!(
        p.sources[0].quality.null_key_policy,
        p.sources[1].quality.null_key_policy
    );
}

#[test]
fn an_unknown_profile_is_an_error_even_without_a_profiles_map() {
    let (loaded, _) = load_path(&path()).unwrap();
    let mut doc = to_value(&loaded.unwrap().project);
    doc["features"][0]["profile"] = json!("nope");
    for profiles in [None, Some(json!({}))] {
        let mut d = doc.clone();
        if let Some(m) = &profiles {
            d["profiles"] = m.clone();
        }
        let (loaded, report) =
            load_project(serde_json::to_string(&d).unwrap().as_bytes(), Format::Json);
        assert!(loaded.is_none(), "profiles = {profiles:?}");
        assert!(
            report
                .diagnostics
                .iter()
                .any(|x| x.code == "PROFILE_UNKNOWN" && x.path == "/features/0/profile"),
            "{profiles:?}: {:#?}",
            report.diagnostics
        );
    }
}

/// An object overriding a profile value with an empty/default value survives
/// load -> emit -> reload: labels [], tags [], offset-free windows, no lifecycle.
#[test]
fn empty_or_default_overrides_of_a_profile_survive_a_round_trip() {
    let (loaded, _) = load_path(&path()).unwrap();
    let mut doc = to_value(&loaded.unwrap().project);
    doc["profiles"] = json!({
        "labelled": {"applies_to": "training_sets", "values": {"spine": {"labels": ["churned"]}}},
        "tagged": {"applies_to": "features", "values": {"tags": ["orders"], "lifecycle": {"status": "active", "note": "reviewed"}}},
    });
    doc["training_sets"][0]["profile"] = json!("labelled");
    doc["training_sets"][0]["spine"]["labels"] = json!([]);
    for (i, f) in doc["features"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        f["profile"] = json!("tagged");
        if i == 0 {
            f["tags"] = json!([]); // override: no tags
        }
    }
    let (loaded, report) = load_project(
        serde_json::to_string(&doc).unwrap().as_bytes(),
        Format::Json,
    );
    assert!(report.passed(), "{:#?}", report.diagnostics);
    let mut p = loaded.unwrap().project;
    assert!(p.training_sets[0].spine.labels.is_empty() && p.features[0].tags.is_empty());
    assert_eq!(p.features[1].tags, vec!["orders".to_string()]);
    // In memory: one feature drops the profile's lifecycle.
    p.features[2].lifecycle = None;
    let text = to_yaml(&p);
    let (again, report) = load_project(text.as_bytes(), Format::Yaml);
    assert!(report.passed(), "{:#?}\n{text}", report.diagnostics);
    assert_eq!(
        again.unwrap().project,
        p,
        "model changed across emit and reload"
    );
}
