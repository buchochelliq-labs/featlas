//! Draft features (FE Atlas specification 0.3.0): recovered features whose contract is not
//! complete yet. They validate loosely, say what is missing, and are never planned, evaluated or
//! generated. Feature sets and training sets may list a draft (a warning), so a recovered
//! project keeps its shape; planning refuses any deployment that would need one.

use crate::diag::{Diagnostic, Stage};
use crate::model::Project;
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
