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
//! fields equal to the profile again, and lists under `profile_unset` the fields an object
//! leaves at their default although its profile supplies them (an empty list, no value: such a
//! field is not written at all, so the profile's value would otherwise come back on the next
//! read). A profile name must exist (an absent `profiles` map counts as empty) and apply to the
//! object's collection (errors at `/<collection>/<i>/profile`).

use crate::diag::{Diagnostic, Stage};
use crate::model::ProfileTarget;
use serde_json::{Map, Value};

const RULE: &str = "FEA-PROF-001";

/// Key listing, as dotted paths (`spine.labels`), the fields an object leaves at their default
/// although its profile supplies them. Written by [`compact`], consumed by [`expand`].
pub const UNSET: &str = "profile_unset";

fn remove_path(obj: &mut Map<String, Value>, path: &str) {
    match path.split_once('.') {
        None => {
            obj.remove(path);
        }
        Some((head, rest)) => {
            if let Some(Value::Object(inner)) = obj.get_mut(head) {
                remove_path(inner, rest);
            }
        }
    }
}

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
    // An absent profiles map is an empty one: names on objects must still resolve.
    let profiles = match doc.get("profiles") {
        None => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(_) => {
            return vec![Diagnostic::new(
                "PROFILE_INVALID",
                Stage::Schema,
                RULE,
                "/profiles",
                "profiles must be a map of name to {applies_to, values}",
            )]
        }
    };
    for (coll, _) in ProfileTarget::ALL {
        let Some(items) = doc.get_mut(coll).and_then(Value::as_array_mut) else {
            continue;
        };
        for (i, item) in items.iter_mut().enumerate() {
            let Some(obj) = item.as_object_mut() else {
                continue;
            };
            let unset = obj.remove(UNSET);
            let Some(name) = obj
                .get("profile")
                .and_then(Value::as_str)
                .map(str::to_string)
            else {
                if unset.is_some() {
                    out.push(Diagnostic::new(
                        "PROFILE_INVALID",
                        Stage::Schema,
                        RULE,
                        format!("/{coll}/{i}/{UNSET}"),
                        format!("{UNSET} needs a profile on the same object"),
                    ));
                }
                continue;
            };
            let path = format!("/{coll}/{i}/profile");
            let unset: Vec<String> = match unset {
                None => Vec::new(),
                Some(Value::Array(a)) if a.iter().all(Value::is_string) => a
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect(),
                Some(_) => {
                    out.push(Diagnostic::new(
                        "PROFILE_INVALID",
                        Stage::Schema,
                        RULE,
                        format!("/{coll}/{i}/{UNSET}"),
                        format!("{UNSET} must be a list of dotted field paths"),
                    ));
                    continue;
                }
            };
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
            // Fields the object leaves at their default instead of inheriting.
            for p in &unset {
                remove_path(obj, p);
            }
        }
    }
    out
}

/// Remove from `own` everything equal to `base` (recursively for maps), and record in `unset`
/// the paths `base` supplies that `own` leaves at their default (absent when serialised).
fn prune(
    own: &mut Map<String, Value>,
    base: &Map<String, Value>,
    prefix: &str,
    unset: &mut Vec<String>,
) {
    for (k, b) in base {
        let path = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        let remove = match (own.get_mut(k), b) {
            (None, _) => {
                unset.push(path);
                false
            }
            (Some(v), b) if v == b => true,
            (Some(Value::Object(o)), Value::Object(bm)) => {
                prune(o, bm, &path, unset);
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
/// profile supplies with the same value, and list under `profile_unset` the fields the profile
/// supplies that the object leaves at their default.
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
            let mut unset = Vec::new();
            prune(obj, &values, "", &mut unset);
            if let (Some(id), false) = (keep_id, obj.contains_key("id")) {
                obj.insert("id".into(), id);
            }
            if !unset.is_empty() {
                obj.insert(
                    UNSET.into(),
                    Value::Array(unset.into_iter().map(Value::String).collect()),
                );
            }
        }
    }
}
