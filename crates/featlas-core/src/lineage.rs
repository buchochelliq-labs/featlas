//! Source-to-source lineage and dbt provenance.
//!
//! A source can be a table that another process builds from other declared sources, for example
//! a feature table that persists a join (feature views cannot join tables). Its column lineage
//! then names those sources: an `origin` of the form `<source id>.<column>` where both are
//! declared in the project is read as a lineage edge; any other origin stays human-readable
//! text (an external table, a raw system, a synthetic statement), exactly as before.
//!
//! dbt provenance is metadata in the `dev.featlas:dbt` extension of a source:
//! `{model: <name>, project?: <name>, unique_id?: <dbt unique id>, depends_on?: [<unique id>]}`.
//! Like every extension it never changes execution (SEM-CONF-002); it is only reported.
//!
//! Problems are warnings: the spec defines `origin` as human-readable text, so an origin that
//! names a declared source but an unknown column, a lineage cycle, or malformed dbt metadata is
//! flagged for review rather than rejected.

use crate::diag::{Diagnostic, Stage};
use crate::model::{Project, Source};
use crate::validate::feature_sources;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

pub const DBT_EXTENSION: &str = "dev.featlas:dbt";
const RULE: &str = "SEM-SRC-004";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ColumnLineage {
    pub column: String,
    pub origin: String,
    /// The declared source the origin names, when it names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_column: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SourceLineageNode {
    pub source: String,
    pub version: String,
    /// The `dev.featlas:dbt` extension, when the source is built by dbt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dbt: Option<Value>,
    /// Declared sources this source's columns come from (sorted).
    pub upstream_sources: Vec<String>,
    pub columns: Vec<ColumnLineage>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Lineage {
    /// Every source reached, the ones features read first, then their upstream sources.
    pub sources: Vec<SourceLineageNode>,
    /// Reached sources with no declared upstream source (sorted).
    pub original_sources: Vec<String>,
}

/// The declared source and column an origin names, if any (`<source id>.<column>`).
pub fn resolve_origin<'a>(p: &'a Project, origin: &str) -> Option<(&'a Source, Option<&'a str>)> {
    p.sources
        .iter()
        .filter_map(|s| {
            origin
                .strip_prefix(&format!("{}.", s.id))
                .map(|rest| (s, rest))
        })
        .max_by_key(|(s, _)| s.id.len())
        .map(|(s, rest)| (s, s.column(rest).map(|c| c.name.as_str())))
}

pub fn dbt(source: &Source) -> Option<&Value> {
    source
        .extensions
        .as_ref()
        .and_then(|e| e.get(DBT_EXTENSION))
}

fn node(p: &Project, s: &Source) -> SourceLineageNode {
    let mut upstream = BTreeSet::new();
    let columns = s
        .lineage
        .upstream_columns
        .iter()
        .map(|u| {
            let (source, source_column) = match resolve_origin(p, &u.origin) {
                Some((src, Some(col))) => {
                    upstream.insert(src.id.clone());
                    (Some(src.id.clone()), Some(col.to_string()))
                }
                _ => (None, None),
            };
            ColumnLineage {
                column: u.column.clone(),
                origin: u.origin.clone(),
                source,
                source_column,
            }
        })
        .collect();
    SourceLineageNode {
        source: s.id.clone(),
        version: s.version.clone(),
        dbt: dbt(s).cloned(),
        upstream_sources: upstream.into_iter().collect(),
        columns,
    }
}

/// Lineage of the given sources and, transitively, of every declared source they come from.
pub fn source_lineage<'a>(p: &Project, roots: impl IntoIterator<Item = &'a str>) -> Lineage {
    let mut queue: Vec<String> = roots.into_iter().map(str::to_string).collect();
    let mut seen = BTreeSet::new();
    let mut sources = Vec::new();
    let mut i = 0;
    while i < queue.len() {
        let id = queue[i].clone();
        i += 1;
        if !seen.insert(id.clone()) {
            continue;
        }
        if let Some(s) = p.source(&id) {
            let n = node(p, s);
            queue.extend(n.upstream_sources.iter().cloned());
            sources.push(n);
        }
    }
    let original_sources = sources
        .iter()
        .filter(|n| n.upstream_sources.is_empty())
        .map(|n| n.source.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    Lineage {
        sources,
        original_sources,
    }
}

/// Lineage of a feature: the sources it (and its dependencies) read, back to the original ones.
pub fn feature_lineage(p: &Project, feature_id: &str) -> Option<Lineage> {
    p.feature(feature_id)?;
    let roots = feature_sources(p, feature_id);
    Some(source_lineage(p, roots.iter().map(String::as_str)))
}

/// Review warnings for source lineage and dbt metadata (part of semantic validation).
pub fn lineage_diagnostics(p: &Project) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let mut edges: HashMap<&str, BTreeSet<String>> = HashMap::new();
    for (si, s) in p.sources.iter().enumerate() {
        for (k, u) in s.lineage.upstream_columns.iter().enumerate() {
            match resolve_origin(p, &u.origin) {
                Some((src, None)) => out.push(
                    Diagnostic::new(
                        "LINEAGE_UNKNOWN_UPSTREAM_COLUMN",
                        Stage::References,
                        RULE,
                        format!("/sources/{si}/lineage/upstream_columns/{k}/origin"),
                        format!("Origin {:?} names declared source {} but no column of it; use <source id>.<column> of a declared column, or describe an external origin", u.origin, src.id),
                    )
                    .warning()
                    .related([s.id.clone(), src.id.clone()]),
                ),
                Some((src, Some(_))) => {
                    edges.entry(s.id.as_str()).or_default().insert(src.id.clone());
                }
                None => {}
            }
        }
        if let Some(v) = dbt(s) {
            if let Some(problem) = dbt_problem(v) {
                out.push(
                    Diagnostic::new(
                        "DBT_EXTENSION_INVALID",
                        Stage::References,
                        RULE,
                        format!("/sources/{si}/extensions/{DBT_EXTENSION}"),
                        format!("{DBT_EXTENSION} on source {}: {problem}. Expected {{model, project?, unique_id?, depends_on?}}", s.id),
                    )
                    .warning()
                    .related([s.id.clone()]),
                );
            }
        }
    }
    // Cycles: a source that is (transitively) its own upstream.
    for (si, s) in p.sources.iter().enumerate() {
        let mut stack: Vec<String> = edges
            .get(s.id.as_str())
            .map(|e| e.iter().cloned().collect())
            .unwrap_or_default();
        let mut seen = BTreeSet::new();
        while let Some(x) = stack.pop() {
            if x == s.id {
                out.push(
                    Diagnostic::new(
                        "LINEAGE_CYCLE",
                        Stage::References,
                        RULE,
                        format!("/sources/{si}/lineage/upstream_columns"),
                        format!(
                            "Source {} is derived from itself through its declared column lineage",
                            s.id
                        ),
                    )
                    .warning()
                    .related([s.id.clone()]),
                );
                break;
            }
            if seen.insert(x.clone()) {
                stack.extend(edges.get(x.as_str()).into_iter().flatten().cloned());
            }
        }
    }
    out
}

fn dbt_problem(v: &Value) -> Option<String> {
    let Some(m) = v.as_object() else {
        return Some("must be an object".into());
    };
    let nonempty = |k: &str| {
        m.get(k)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    };
    if !nonempty("model") {
        return Some("model must be a non-empty string".into());
    }
    for k in ["project", "unique_id"] {
        if m.contains_key(k) && !nonempty(k) {
            return Some(format!("{k} must be a non-empty string"));
        }
    }
    if let Some(d) = m.get("depends_on") {
        if !d
            .as_array()
            .is_some_and(|a| a.iter().all(|x| x.as_str().is_some_and(|s| !s.is_empty())))
        {
            return Some("depends_on must be a list of non-empty strings".into());
        }
    }
    if let Some(k) = m
        .keys()
        .find(|k| !["model", "project", "unique_id", "depends_on"].contains(&k.as_str()))
    {
        return Some(format!("unknown key {k}"));
    }
    None
}
