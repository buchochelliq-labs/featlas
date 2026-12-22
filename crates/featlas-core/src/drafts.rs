//! Draft features (FE Atlas specification 0.3.0): recovered features whose contract is not
//! complete yet. They validate loosely, say what is missing, and are never planned, evaluated or
//! generated. Feature sets and training sets may list a draft (a warning), so a recovered
//! project keeps its shape; planning refuses any deployment that would need one.
//!
//! A draft may carry `examples`: rows recovered with it (inputs and the existing system's
//! output). They are checked loosely and never executed; [`complete_draft`] replaces the draft
//! with its completed feature and turns the examples into an acceptance suite.

use crate::diag::{Diagnostic, Stage};
use crate::model::{
    AcceptanceSuite, DraftFeature, Feature, Project, RecordSemantics, RelationshipTemporal,
    Transform,
};
use crate::time::Instant;
use crate::validate::{dependency_order, feature_sources};
use serde_json::{json, Value};
use std::collections::BTreeSet;

const RULE: &str = "FEA-DRAFT-001";

/// Top-level fields of a complete feature (the 0.3.0 schema's required list).
pub const FEATURE_FIELDS: &[&str] = &[
    "id",
    "version",
    "name",
    "description",
    "owner",
    "entity",
    "output",
    "inputs",
    "dependencies",
    "time",
    "transform",
    "lineage",
    "missingness",
    "quality",
    "history",
    "acceptance",
];

/// Loose checks plus one informational diagnostic per draft listing what is missing.
pub fn draft_diagnostics(p: &Project) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, d) in p.draft_features.iter().enumerate() {
        let base = format!("/draft_features/{i}");
        if p.feature(&d.id).is_some() || !seen.insert(d.id.as_str()) {
            out.push(
                Diagnostic::new(
                    "DUPLICATE_ID",
                    Stage::References,
                    RULE,
                    format!("{base}/id"),
                    format!(
                        "Draft feature id {} is already used by a feature or another draft",
                        d.id
                    ),
                )
                .related([d.id.clone()]),
            );
        }
        if let Some(e) = d.entity.as_deref().filter(|e| p.entity(e).is_none()) {
            out.push(
                Diagnostic::new(
                    "DRAFT_UNKNOWN_ENTITY",
                    Stage::References,
                    RULE,
                    format!("{base}/entity"),
                    format!("Draft {} names undeclared entity {e}", d.id),
                )
                .warning()
                .related([d.id.clone()]),
            );
        }
        // Fields of a complete feature that are neither recovered nor listed as missing.
        let have: BTreeSet<&str> = d
            .definition
            .iter()
            .flat_map(|m| m.keys().map(String::as_str))
            .chain(["id"])
            .chain(d.version.as_ref().map(|_| "version"))
            .chain(d.name.as_ref().map(|_| "name"))
            .chain(d.description.as_ref().map(|_| "description"))
            .chain(d.entity.as_ref().map(|_| "entity"))
            .collect();
        let listed = |f: &str| {
            d.missing
                .iter()
                .any(|m| m == f || m.starts_with(&format!("{f}.")))
        };
        let unlisted: Vec<&str> = FEATURE_FIELDS
            .iter()
            .copied()
            .filter(|f| !have.contains(f) && !listed(f))
            .collect();
        if !unlisted.is_empty() {
            out.push(
                Diagnostic::new(
                    "DRAFT_MISSING_UNDECLARED",
                    Stage::References,
                    RULE,
                    format!("{base}/missing"),
                    format!(
                        "Draft {} also lacks {} (not recovered and not listed in missing)",
                        d.id,
                        unlisted.join(", ")
                    ),
                )
                .warning()
                .related([d.id.clone()]),
            );
        }
        out.extend(example_diagnostics(p, &base, d));
        if !d.examples.is_empty() {
            out.push(
                Diagnostic::new("DRAFT_EXAMPLES_UNVERIFIED", Stage::References, RULE, format!("{base}/examples"), format!("{} has {} unverified example(s): recovered from the existing system, never executed; they become acceptance cases when the draft is completed", d.id, d.examples.len()))
                    .info()
                    .related([d.id.clone()]),
            );
        }
        out.push(
            Diagnostic::new("DRAFT_FEATURE", Stage::References, RULE, base.clone(), format!("{} is a draft feature: it is not planned or generated until completed. Missing: {}", d.id, d.missing.join("; ")))
                .info()
                .related([d.id.clone()]),
        );
    }
    out
}

/// Message used when planning or generation meets a draft.
pub fn refusal(p: &Project, id: &str) -> Option<String> {
    p.draft_feature(id).map(|d| format!("{id} is a draft feature and cannot be planned or generated; complete it (missing: {}) and move it to features first", d.missing.join("; ")))
}

fn warn(code: &str, path: String, msg: String, id: &str) -> Diagnostic {
    Diagnostic::new(code, Stage::References, RULE, path, msg)
        .warning()
        .related([id.to_string()])
}

/// Loose checks of a draft's examples: valid times, declared sources, row columns that match.
fn example_diagnostics(p: &Project, base: &str, d: &DraftFeature) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for (k, e) in d.examples.iter().enumerate() {
        let path = format!("{base}/examples/{k}");
        let times = [
            Some(("as_of", &e.as_of)),
            e.coverage.as_ref().map(|c| ("coverage/start", &c.start)),
            e.coverage.as_ref().map(|c| ("coverage/end", &c.end)),
        ];
        for (field, t) in times.into_iter().flatten() {
            if let Err(m) = Instant::parse(t) {
                out.push(warn(
                    "DRAFT_EXAMPLE_TIME",
                    format!("{path}/{field}"),
                    format!("Example {k} of {}: {m}", d.id),
                    &d.id,
                ));
            }
        }
        for (sid, rows) in &e.source_rows {
            let Some(src) = p.source(sid) else {
                out.push(warn(
                    "DRAFT_EXAMPLE_UNKNOWN_SOURCE",
                    format!("{path}/source_rows/{sid}"),
                    format!(
                        "Example {k} of {} has rows for undeclared source {sid}",
                        d.id
                    ),
                    &d.id,
                ));
                continue;
            };
            let declared: BTreeSet<&str> = src.columns.iter().map(|c| c.name.as_str()).collect();
            for (r, row) in rows.as_array().into_iter().flatten().enumerate() {
                let have: BTreeSet<&str> = row
                    .as_object()
                    .map(|m| m.keys().map(String::as_str).collect())
                    .unwrap_or_default();
                if have != declared {
                    out.push(warn(
                        "DRAFT_EXAMPLE_COLUMNS",
                        format!("{path}/source_rows/{sid}/{r}"),
                        format!("Example {k} of {}: a {sid} row must have exactly the source's columns (missing {:?}, extra {:?}) to become a test case", d.id, declared.difference(&have).collect::<Vec<_>>(), have.difference(&declared).collect::<Vec<_>>()),
                        &d.id,
                    ));
                }
            }
        }
    }
    out
}

/// Capabilities a case for `feature` needs: its transforms and those of its dependencies,
/// relationship joins, revision reconstruction for versioned sources, and as-known reading.
pub fn case_capabilities(p: &Project, feature: &str) -> Vec<String> {
    let mut caps = BTreeSet::from(["core.source_as_known".to_string()]);
    for fid in dependency_order(p, &[feature.to_string()]) {
        let Some(f) = p.feature(&fid) else { continue };
        if f.time.window.offset_seconds > 0 {
            caps.insert("core.window_offset".into());
        }
        match &f.transform {
            Transform::Aggregate { .. } => caps.insert("core.aggregate".into()),
            Transform::Recency { .. } => caps.insert("core.recency".into()),
            Transform::Lookup { .. } => caps.insert("core.lookup".into()),
            Transform::Expression { .. } => caps.insert("core.expression".into()),
            Transform::Learned { .. } | Transform::Custom { .. } => false,
        };
        if let Some((_, joins, _, _)) = f.transform.row_shape() {
            for j in joins {
                let as_of = p
                    .relationship(&j.relationship)
                    .is_some_and(|r| matches!(r.temporal, RelationshipTemporal::AsOf { .. }));
                caps.insert(
                    if as_of {
                        "core.as_of_join"
                    } else {
                        "core.relationship_join"
                    }
                    .into(),
                );
            }
        }
        for sid in feature_sources(p, &fid) {
            if p.source(&sid)
                .is_some_and(|s| matches!(s.record_semantics, RecordSemantics::Versioned { .. }))
            {
                caps.insert("core.revision_reconstruction".into());
            }
        }
    }
    caps.into_iter().collect()
}

/// Acceptance cases from a draft's examples, for its completed feature in `p`.
pub fn example_cases(p: &Project, draft: &DraftFeature) -> Result<Vec<Value>, String> {
    let f = p
        .feature(&draft.id)
        .ok_or_else(|| format!("{} has no completed feature in the project yet", draft.id))?;
    let entity = p
        .entity(&f.entity)
        .ok_or_else(|| format!("entity {} is not declared", f.entity))?;
    let caps = case_capabilities(p, &f.id);
    let tail = crate::drafter::ident(draft.id.rsplit('.').next().unwrap_or(&draft.id));
    let mut cases = Vec::new();
    for (k, e) in draft.examples.iter().enumerate() {
        let mut sources: BTreeSet<String> = feature_sources(p, &f.id).into_iter().collect();
        sources.insert(entity.population.source.clone());
        sources.extend(e.source_rows.keys().cloned());
        let (start, end) = match &e.coverage {
            Some(c) => (c.start.clone(), c.end.clone()),
            None => (f.history.earliest_as_of.clone(), e.as_of.clone()),
        };
        let mut source_rows = serde_json::Map::new();
        for sid in &sources {
            source_rows.insert(
                sid.clone(),
                e.source_rows.get(sid).cloned().unwrap_or_else(|| json!([])),
            );
        }
        let population: Vec<Value> = if e.population_rows.is_empty() {
            let mut seen = Vec::new();
            for r in &e.expected {
                let v = Value::Object(r.entity_keys.clone());
                if !seen.contains(&v) {
                    seen.push(v);
                }
            }
            seen
        } else {
            e.population_rows
                .iter()
                .cloned()
                .map(Value::Object)
                .collect()
        };
        cases.push(json!({
            "id": format!("{tail}_recovered_{k}"),
            "name": format!("{}: recovered example {k}", f.name),
            "description": e.description.clone().unwrap_or_else(|| format!("Recovered with draft {}: the existing system's output for these rows. Review the states by hand.", draft.id)),
            "feature": {"id": f.id, "version": f.version},
            "as_of": e.as_of,
            "population_rows": population,
            "source_rows": source_rows,
            "context": {
                "mode": "source_as_known",
                "capabilities": caps,
                "source_status": sources.iter().map(|s| json!({"source": s, "state": "available", "coverage_start": start, "coverage_end": end})).collect::<Vec<_>>(),
            },
            "expected": {"rows": e.expected.iter().map(|r| json!({"entity_keys": r.entity_keys, "value": r.value, "state": r.state.clone().unwrap_or_else(|| "ok".into())})).collect::<Vec<_>>()},
        }));
    }
    Ok(cases)
}

/// Replace draft `feature.id` with its completed `feature`; its examples become the acceptance
/// suite `<name>_recovered` (returned). Validate the project afterwards.
pub fn complete_draft(p: &mut Project, feature: Feature) -> Result<Option<String>, String> {
    let i = p
        .draft_features
        .iter()
        .position(|d| d.id == feature.id)
        .ok_or_else(|| format!("{} is not a draft feature", feature.id))?;
    if p.feature(&feature.id).is_some() {
        return Err(format!("{} is already a feature", feature.id));
    }
    let draft = p.draft_features.remove(i);
    p.features.push(feature);
    let cases = example_cases(p, &draft)?;
    if cases.is_empty() {
        return Ok(None);
    }
    let id = format!("{}_recovered", crate::drafter::ident(&draft.id));
    let suite: AcceptanceSuite = serde_json::from_value(json!({
        "id": id, "version": "1.0.0", "name": format!("{} recovered examples", draft.id),
        "description": "Examples recovered with the draft feature; expected values are the existing system's outputs.",
        "runner": "reference", "cases": cases,
    }))
    .map_err(|e| format!("recovered examples do not form an acceptance suite: {e}"))?;
    p.acceptance_suites.push(suite);
    Ok(Some(id))
}
