//! Source-to-source lineage and build provenance (FE Atlas specification 0.3.0).
//!
//! A source can be a table built from other declared sources, for example a feature table that
//! persists a join (feature views cannot join tables). Three tool-neutral fields describe it:
//!
//! * a column's `origin: {source, column}` names the declared column it comes from (text origins
//!   are external and are not followed);
//! * `persisted_join: {base, relationships}` says which declared sources are joined;
//! * `build: {tool, project?, reference, depends_on}` says how the table is built. A
//!   `depends_on` entry equal to another source's `build.reference` (same tool) links the two;
//!   other entries are external references, kept as text.
//!
//! Nothing here is specific to a tool: tool-specific checks belong in adapters or extensions.
//! Problems are warnings for now (FEA-LIN-001/002, FEA-BUILD-001): an origin naming an
//! undeclared source or column, a lineage cycle, two sources claiming one build reference.

use crate::diag::{Diagnostic, Stage};
use crate::model::{Build, Origin, PersistedJoin, Project, Source};
use crate::validate::feature_sources;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ColumnLineage {
    pub column: String,
    pub origin: Origin,
    /// The declared source and column the origin names, when it names one that exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_column: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SourceLineageNode {
    pub source: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build: Option<Build>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub persisted_join: Option<PersistedJoin>,
    /// Declared sources this source is built from (sorted): column origins, the persisted join's
    /// sources and build dependencies that resolve to another source.
    pub upstream_sources: Vec<String>,
    pub columns: Vec<ColumnLineage>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Lineage {
    /// Every source reached: the ones features read first, then their upstream sources.
    pub sources: Vec<SourceLineageNode>,
    /// Reached sources with no declared upstream source (sorted).
    pub original_sources: Vec<String>,
}

/// Declared sources a source is built from, with the reason for each edge.
pub fn upstream_edges(p: &Project, s: &Source) -> BTreeSet<String> {
    let mut up = BTreeSet::new();
    for u in &s.lineage.upstream_columns {
        if let Some(r) = u.origin.column_ref() {
            if p.source(&r.source).is_some() {
                up.insert(r.source.clone());
            }
        }
    }
    if let Some(j) = &s.persisted_join {
        if p.source(&j.base).is_some() {
            up.insert(j.base.clone());
        }
        for rid in &j.relationships {
            if let Some(r) = p.relationship(rid) {
                for e in [&r.from.source, &r.to.source] {
                    if p.source(e).is_some() {
                        up.insert(e.clone());
                    }
                }
            }
        }
    }
    if let Some(b) = &s.build {
        for d in &b.depends_on {
            for other in &p.sources {
                if other
                    .build
                    .as_ref()
                    .is_some_and(|ob| ob.tool == b.tool && ob.reference.as_ref() == Some(d))
                {
                    up.insert(other.id.clone());
                }
            }
        }
    }
    up.remove(&s.id);
    up
}

fn node(p: &Project, s: &Source) -> SourceLineageNode {
    let columns = s
        .lineage
        .upstream_columns
        .iter()
        .map(|u| {
            let resolved = u.origin.column_ref().filter(|r| {
                p.source(&r.source)
                    .is_some_and(|src| src.column(&r.column).is_some())
            });
            ColumnLineage {
                column: u.column.clone(),
                origin: u.origin.clone(),
                source: resolved.map(|r| r.source.clone()),
                source_column: resolved.map(|r| r.column.clone()),
            }
        })
        .collect();
    SourceLineageNode {
        source: s.id.clone(),
        version: s.version.clone(),
        build: s.build.clone(),
        persisted_join: s.persisted_join.clone(),
        upstream_sources: upstream_edges(p, s).into_iter().collect(),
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

/// The declared columns a source column is a copy of, transitively (including itself): origins
/// with `derivation: computed` are not followed. Used by the label-leakage check.
pub fn column_copies(p: &Project, source: &str, column: &str) -> BTreeSet<(String, String)> {
    ancestry(p, source, column, true)
}

/// The declared columns a source column comes from (copied or computed), transitively
/// (including itself).
pub fn column_ancestry(p: &Project, source: &str, column: &str) -> BTreeSet<(String, String)> {
    ancestry(p, source, column, false)
}

fn ancestry(
    p: &Project,
    source: &str,
    column: &str,
    copies_only: bool,
) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    let mut stack = vec![(source.to_string(), column.to_string())];
    while let Some((s, c)) = stack.pop() {
        if !out.insert((s.clone(), c.clone())) {
            continue;
        }
        if let Some(src) = p.source(&s) {
            for u in src
                .lineage
                .upstream_columns
                .iter()
                .filter(|u| u.column == c)
            {
                if let Some(r) = u
                    .origin
                    .column_ref()
                    .filter(|r| !copies_only || r.derivation.is_copy())
                {
                    stack.push((r.source.clone(), r.column.clone()));
                }
            }
        }
    }
    out
}

fn warn(code: &str, rule: &str, path: String, message: String, related: Vec<String>) -> Diagnostic {
    Diagnostic::new(code, Stage::References, rule, path, message)
        .warning()
        .related(related)
}

/// Review warnings for column origins and build provenance (part of semantic validation).
pub fn lineage_diagnostics(p: &Project) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for (si, s) in p.sources.iter().enumerate() {
        for (k, u) in s.lineage.upstream_columns.iter().enumerate() {
            let Some(r) = u.origin.column_ref() else {
                continue;
            };
            let path = format!("/sources/{si}/lineage/upstream_columns/{k}/origin");
            match p.source(&r.source) {
                None => out.push(warn(
                    "LINEAGE_UNKNOWN_SOURCE",
                    "FEA-LIN-001",
                    format!("{path}/source"),
                    format!(
                        "Column {} of source {} comes from undeclared source {}",
                        u.column, s.id, r.source
                    ),
                    vec![s.id.clone(), r.source.clone()],
                )),
                Some(src) if src.column(&r.column).is_none() => out.push(warn(
                    "LINEAGE_UNKNOWN_UPSTREAM_COLUMN",
                    "FEA-LIN-001",
                    format!("{path}/column"),
                    format!(
                        "Column {} of source {} comes from {}.{}, which is not a declared column",
                        u.column, s.id, r.source, r.column
                    ),
                    vec![s.id.clone(), r.source.clone()],
                )),
                Some(_) => {}
            }
        }
    }
    // One build reference per tool (and project) identifies one table.
    let mut refs: BTreeMap<(String, Option<String>, String), Vec<usize>> = BTreeMap::new();
    for (si, s) in p.sources.iter().enumerate() {
        if let Some((b, r)) = s
            .build
            .as_ref()
            .and_then(|b| b.reference.as_ref().map(|r| (b, r)))
        {
            refs.entry((b.tool.clone(), b.project.clone(), r.clone()))
                .or_default()
                .push(si);
        }
    }
    for ((tool, _, reference), idx) in refs.into_iter().filter(|(_, v)| v.len() > 1) {
        for si in &idx[1..] {
            out.push(warn(
                "BUILD_DUPLICATE_REFERENCE",
                "FEA-BUILD-001",
                format!("/sources/{si}/build/reference"),
                format!(
                    "Sources {} all claim {tool} reference {reference}",
                    idx.iter()
                        .map(|i| p.sources[*i].id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                idx.iter().map(|i| p.sources[*i].id.clone()).collect(),
            ));
        }
    }
    // Cycles: a source that is (transitively) its own upstream. Self-edges count.
    let edges: BTreeMap<&str, BTreeSet<String>> = p
        .sources
        .iter()
        .map(|s| {
            let mut e = upstream_edges(p, s);
            let self_ref = s
                .lineage
                .upstream_columns
                .iter()
                .any(|u| u.origin.column_ref().is_some_and(|r| r.source == s.id))
                || s.persisted_join.as_ref().is_some_and(|j| j.base == s.id)
                || s.build.as_ref().is_some_and(|b| {
                    b.reference
                        .as_ref()
                        .is_some_and(|r| b.depends_on.contains(r))
                });
            if self_ref {
                e.insert(s.id.clone());
            }
            (s.id.as_str(), e)
        })
        .collect();
    for (si, s) in p.sources.iter().enumerate() {
        let mut stack: Vec<String> = edges
            .get(s.id.as_str())
            .map(|e| e.iter().cloned().collect())
            .unwrap_or_default();
        let mut seen = BTreeSet::new();
        while let Some(x) = stack.pop() {
            if x == s.id {
                out.push(warn(
                    "LINEAGE_CYCLE",
                    "FEA-LIN-002",
                    format!("/sources/{si}"),
                    format!("Source {} is built from itself through its declared origins, persisted join or build dependencies", s.id),
                    vec![s.id.clone()],
                ));
                break;
            }
            if seen.insert(x.clone()) {
                stack.extend(edges.get(x.as_str()).into_iter().flatten().cloned());
            }
        }
    }
    out
}
