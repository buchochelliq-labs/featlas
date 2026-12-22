//! Profiles (FE Atlas specification 0.3.0, FEA-PROF-001): named shared defaults.
//!
//! ```yaml
//! profiles:
//!   standard_source:
//!     applies_to: sources
//!     values: {quality: {...}, retention: {...}}
//! sources:
//! - id: orders
//!   profile: standard_source     # inherits quality and retention
//! ```
//!
//! Reading a document expands every object that names a profile: the profile's `values` fill
//! the fields the object does not set (maps merge recursively, lists and scalars replace), before
//! schema validation, so everything downstream sees complete objects and identities do not depend
//! on how a document was written. Writing ([`compact`], used by `crate::emit`) removes the
//! fields equal to the profile again. A profile name must exist and apply to the object's
//! collection (errors at `/<collection>/<i>/profile`).

use crate::diag::{Diagnostic, Stage};
use crate::model::ProfileTarget;
use serde_json::{Map, Value};

const RULE: &str = "FEA-PROF-001";

fn merge(base: &Map<String, Value>, own: &Map<String, Value>) -> Map<String, Value> {
    let mut out = base.clone();
    for (k, v) in own {
        let merged = match (out.get(k), v) {
            (Some(Value::Object(b)), Value::Object(o)) => Value::Object(merge(b, o)),
            _ => v.clone(),
        };
        out.insert(k.clone(), merged);
    }
    // Keep the object's own key order first, then inherited keys.
    let mut ordered = Map::new();
    for k in own.keys() {
        ordered.insert(k.clone(), out[k].clone());
    }
    for (k, v) in out {
        if !ordered.contains_key(&k) {
            ordered.insert(k, v);
        }
    }
    ordered
}

/// Expand profiles in a document value. Returns schema-stage diagnostics; the value is expanded
/// only where its profile resolves.
pub fn expand(doc: &mut Value) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let Some(profiles) = doc.get("profiles").cloned() else {
        return out;
    };
    let Some(profiles) = profiles.as_object() else {
        return vec![Diagnostic::new(
            "PROFILE_INVALID",
            Stage::Schema,
            RULE,
            "/profiles",
            "profiles must be a map of name to {applies_to, values}",
        )];
    };
    for (coll, _) in ProfileTarget::ALL {
        let Some(items) = doc.get_mut(coll).and_then(Value::as_array_mut) else {
            continue;
        };
        for (i, item) in items.iter_mut().enumerate() {
            let Some(obj) = item.as_object_mut() else {
                continue;
            };
            let Some(name) = obj
                .get("profile")
                .and_then(Value::as_str)
                .map(str::to_string)
            else {
                continue;
            };
            let path = format!("/{coll}/{i}/profile");
            let Some(profile) = profiles.get(&name) else {
                out.push(Diagnostic::new(
                    "PROFILE_UNKNOWN",
                    Stage::Schema,
                    RULE,
                    path,
                    format!("Profile {name} is not declared under profiles"),
                ));
                continue;
            };
            if profile.get("applies_to").and_then(Value::as_str) != Some(coll) {
                out.push(Diagnostic::new(
                    "PROFILE_WRONG_KIND",
                    Stage::Schema,
                    RULE,
                    path,
                    format!(
                        "Profile {name} applies to {}, not {coll}",
                        profile
                            .get("applies_to")
                            .and_then(Value::as_str)
                            .unwrap_or("?")
                    ),
                ));
                continue;
            }
            let Some(values) = profile.get("values").and_then(Value::as_object) else {
                out.push(Diagnostic::new(
                    "PROFILE_INVALID",
                    Stage::Schema,
                    RULE,
                    format!("/profiles/{name}/values"),
                    "values must be a map of fields",
                ));
                continue;
            };
            *obj = merge(values, obj);
        }
    }
    out
}

/// Remove from `own` everything equal to `base` (recursively for maps).
fn prune(own: &mut Map<String, Value>, base: &Map<String, Value>) {
    for (k, b) in base {
        let remove = match (own.get_mut(k), b) {
            (Some(v), b) if v == b => true,
            (Some(Value::Object(o)), Value::Object(bm)) => {
                prune(o, bm);
                o.is_empty()
            }
            _ => false,
        };
        if remove {
            own.remove(k);
        }
    }
}

/// The inverse of [`expand`] on a fully expanded document value: drop every field an object's
/// profile supplies with the same value.
pub fn compact(doc: &mut Value) {
    let Some(profiles) = doc.get("profiles").and_then(Value::as_object).cloned() else {
        return;
    };
    for (coll, _) in ProfileTarget::ALL {
        let Some(items) = doc.get_mut(coll).and_then(Value::as_array_mut) else {
            continue;
        };
        for item in items.iter_mut() {
            let Some(obj) = item.as_object_mut() else {
                continue;
            };
            let Some(values) = obj
                .get("profile")
                .and_then(Value::as_str)
                .and_then(|n| profiles.get(n))
                .filter(|p| p.get("applies_to").and_then(Value::as_str) == Some(coll))
                .and_then(|p| p.get("values"))
                .and_then(Value::as_object)
                .cloned()
            else {
                continue;
            };
            let keep_id = obj.get("id").cloned();
            prune(obj, &values);
            if let (Some(id), false) = (keep_id, obj.contains_key("id")) {
                obj.insert("id".into(), id);
            }
        }
    }
}
