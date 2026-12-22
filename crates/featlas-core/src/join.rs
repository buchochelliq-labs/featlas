//! Persisted joins (FE Atlas specification 0.3.0): validation and an optional, platform-neutral
//! SQL generator for the join `SELECT`.
//!
//! A source with `persisted_join: {base, relationships}` is a table whose rows are the base
//! source's rows joined, through declared relationships, with other declared sources. Feature
//! views read one table, so this is how a feature that needs a join is expressed. Each column of
//! the persisted source names its origin (`{source, column}`) in the base or a joined source.
//!
//! [`join_select`] writes the `SELECT` that builds the table (ANSI SQL with logical names);
//! adapters pass their own table names, column names and quoting.
//! It is a starting point for whatever builds the table (a transformation tool, a job); nothing
//! here runs it. Semantics the `SELECT` cannot enforce are returned as notes.

use crate::diag::{Diagnostic, Stage};
use crate::model::{
    JoinType, NullKeys, Project, RecordSemantics, RelationshipTemporal, Source, Unmatched,
};
use serde::Serialize;
use std::collections::BTreeMap;

const RULE: &str = "FEA-JOIN-001";

/// Errors in persisted-join declarations (part of semantic validation).
pub fn join_diagnostics(p: &Project) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for (si, s) in p.sources.iter().enumerate() {
        let Some(j) = &s.persisted_join else { continue };
        let base_path = format!("/sources/{si}/persisted_join");
        let mut err = |code: &str, path: String, msg: String| {
            out.push(
                Diagnostic::new(code, Stage::References, RULE, path, msg).related([s.id.clone()]),
            );
        };
        if p.source(&j.base).is_none() {
            err(
                "PERSISTED_JOIN_UNKNOWN_BASE",
                format!("{base_path}/base"),
                format!("Base source {} is not declared", j.base),
            );
        }
        if j.base == s.id {
            err(
                "PERSISTED_JOIN_SELF",
                format!("{base_path}/base"),
                format!("Source {} cannot be built from itself", s.id),
            );
        }
        // Sources whose columns this table may take: the base and each relationship's target.
        let mut sides: BTreeMap<String, Option<JoinType>> =
            BTreeMap::from([(j.base.clone(), None)]);
        for (k, rid) in j.relationships.iter().enumerate() {
            let path = format!("{base_path}/relationships/{k}");
            let Some(r) = p.relationship(rid) else {
                err(
                    "PERSISTED_JOIN_UNKNOWN_RELATIONSHIP",
                    path,
                    format!("Relationship {rid} is not declared"),
                );
                continue;
            };
            if r.from.source != j.base {
                err("PERSISTED_JOIN_RELATIONSHIP_NOT_FROM_BASE", path.clone(), format!("Relationship {rid} starts at {}, not at the base source {}; only joins from the base are supported", r.from.source, j.base));
            }
            if r.to.source == s.id {
                err(
                    "PERSISTED_JOIN_SELF",
                    path.clone(),
                    format!("Relationship {rid} joins source {} to itself", s.id),
                );
            }
            if sides.contains_key(&r.to.source) {
                err(
                    "PERSISTED_JOIN_DUPLICATE_TARGET",
                    path,
                    format!(
                        "Source {} is joined more than once; column origins would be ambiguous",
                        r.to.source
                    ),
                );
            } else {
                sides.insert(
                    r.to.source.clone(),
                    Some(effective_join(r.join_type, r.unmatched)),
                );
            }
        }
        for (ci, c) in s.columns.iter().enumerate() {
            let k = s
                .lineage
                .upstream_columns
                .iter()
                .position(|u| u.column == c.name);
            let path = match k {
                Some(k) => format!("/sources/{si}/lineage/upstream_columns/{k}/origin"),
                None => format!("/sources/{si}/columns/{ci}"),
            };
            let origin = k.and_then(|k| s.lineage.upstream_columns[k].origin.column_ref());
            let Some(r) = origin else {
                err(
                    "PERSISTED_JOIN_COLUMN_ORIGIN",
                    path,
                    format!(
                        "Column {} of persisted join {} needs an origin {{source, column}} in {}",
                        c.name,
                        s.id,
                        sides.keys().cloned().collect::<Vec<_>>().join(" or ")
                    ),
                );
                continue;
            };
            if !r.derivation.is_copy() {
                err(
                    "PERSISTED_JOIN_COLUMN_ORIGIN",
                    path,
                    format!(
                        "Column {} is computed from {}.{}, but a persisted join only copies columns; use derivation: copy",
                        c.name, r.source, r.column
                    ),
                );
                continue;
            }
            let Some(side) = sides.get(&r.source) else {
                err(
                    "PERSISTED_JOIN_COLUMN_ORIGIN",
                    path,
                    format!(
                        "Column {} comes from {}, which this join does not read (it reads {})",
                        c.name,
                        r.source,
                        sides.keys().cloned().collect::<Vec<_>>().join(", ")
                    ),
                );
                continue;
            };
            let Some(oc) = p.source(&r.source).and_then(|o| o.column(&r.column)) else {
                continue;
            }; // reported by lineage checks
            if oc.ty != c.ty {
                err(
                    "PERSISTED_JOIN_TYPE_MISMATCH",
                    format!("/sources/{si}/columns/{ci}/type"),
                    format!(
                        "Column {} is {} but its origin {}.{} is {}",
                        c.name,
                        c.ty.as_str(),
                        r.source,
                        r.column,
                        oc.ty.as_str()
                    ),
                );
            }
            if *side == Some(JoinType::Left) && !c.nullable {
                err("PERSISTED_JOIN_NULLABILITY", format!("/sources/{si}/columns/{ci}/nullable"), format!("Column {} comes from left-joined source {}, so it is null for rows without a match; declare it nullable", c.name, r.source));
            }
        }
    }
    out
}

/// LEFT unless the relationship is inner or drops unmatched rows.
fn effective_join(join_type: JoinType, unmatched: Unmatched) -> JoinType {
    if join_type == JoinType::Inner || unmatched == Unmatched::Drop {
        JoinType::Inner
    } else {
        JoinType::Left
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JoinSql {
    pub source: String,
    pub sql: String,
    /// Semantics the SELECT does not enforce, for whoever builds and checks the table.
    pub notes: Vec<String>,
}

/// How an adapter names things: table of a source, physical column of a source column, quoting.
pub struct Naming<'a> {
    pub table: &'a dyn Fn(&Source) -> Result<String, String>,
    pub column: &'a dyn Fn(&Source, &str) -> String,
    pub quote: &'a dyn Fn(&str) -> String,
}

fn ansi_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// The join SELECT with logical names, ANSI double-quoted identifiers.
pub fn plain_join_sql(p: &Project, source: &str) -> Result<JoinSql, String> {
    join_select(
        p,
        source,
        &Naming {
            table: &|s: &Source| Ok(ansi_quote(&s.id)),
            column: &|_, c| c.to_string(),
            quote: &ansi_quote,
        },
    )
}

/// The SELECT that builds persisted-join source `source`, named by `naming`.
pub fn join_select(p: &Project, source: &str, naming: &Naming) -> Result<JoinSql, String> {
    let s = p
        .source(source)
        .ok_or_else(|| format!("Unknown source {source}"))?;
    let j = s
        .persisted_join
        .as_ref()
        .ok_or_else(|| format!("Source {source} is not a persisted join"))?;
    let base = p
        .source(&j.base)
        .ok_or_else(|| format!("Base source {} is not declared", j.base))?;
    let q = naming.quote;
    let col =
        |src: &Source, alias: &str, c: &str| format!("{alias}.{}", q(&(naming.column)(src, c)));
    let mut aliases: BTreeMap<&str, String> = BTreeMap::from([(base.id.as_str(), "b".to_string())]);
    let mut joins = Vec::new();
    let mut notes = Vec::new();
    for (k, rid) in j.relationships.iter().enumerate() {
        let r = p
            .relationship(rid)
            .ok_or_else(|| format!("Relationship {rid} is not declared"))?;
        if r.from.source != base.id {
            return Err(format!(
                "Relationship {rid} does not start at the base source {}",
                base.id
            ));
        }
        let to = p
            .source(&r.to.source)
            .ok_or_else(|| format!("Source {} is not declared", r.to.source))?;
        let alias = format!("j{}", k + 1);
        if aliases.insert(to.id.as_str(), alias.clone()).is_some() {
            return Err(format!("Source {} is joined more than once", to.id));
        }
        let mut on: Vec<String> = r
            .from
            .columns
            .iter()
            .zip(&r.to.columns)
            .map(|(a, b)| format!("{} = {}", col(base, "b", a), col(to, &alias, b)))
            .collect();
        match &r.temporal {
            RelationshipTemporal::AsOf {
                valid_from,
                valid_to,
                ..
            } => {
                let t = col(base, "b", &base.time.event_time);
                on.push(format!("{} <= {t}", col(to, &alias, valid_from)));
                on.push(format!(
                    "({} IS NULL OR {t} < {})",
                    col(to, &alias, valid_to),
                    col(to, &alias, valid_to)
                ));
                notes.push(format!("{rid}: {} rows are matched by valid time at the base row's event time; their availability at feature as-of is not applied in a persisted table, so the table's own availability time must cover it.", to.id));
            }
            RelationshipTemporal::None => {
                if matches!(to.record_semantics, RecordSemantics::Versioned { .. }) {
                    notes.push(format!("{rid}: joins the current rows of versioned source {}, not its state at each row's time; this is not point in time.", to.id));
                }
            }
        }
        let kind = if effective_join(r.join_type, r.unmatched) == JoinType::Inner {
            "INNER JOIN"
        } else {
            "LEFT JOIN"
        };
        joins.push(format!(
            "{kind} {} AS {alias}\n  ON {}",
            (naming.table)(to)?,
            on.join("\n  AND ")
        ));
        if r.unmatched == Unmatched::Error {
            notes.push(format!("{rid}: unmatched base rows must fail (unmatched: error); check that every {} row has a match before publishing.", base.id));
        }
        if r.null_keys == NullKeys::Error {
            notes.push(format!("{rid}: null join keys must fail (null_keys: error); check {} for nulls before publishing.", r.from.columns.join(", ")));
        }
        notes.push(format!("{rid}: a key that matches more than one {} row must fail (multiple_matches: {}); the SELECT does not check it.", to.id, r.multiple_matches));
    }
    let mut select = Vec::new();
    for c in &s.columns {
        let r = s
            .lineage
            .upstream_columns
            .iter()
            .find(|u| u.column == c.name)
            .and_then(|u| u.origin.column_ref())
            .ok_or_else(|| format!("Column {} has no origin {{source, column}}", c.name))?;
        let alias = aliases.get(r.source.as_str()).ok_or_else(|| {
            format!(
                "Column {} comes from {}, which the join does not read",
                c.name, r.source
            )
        })?;
        let from = p
            .source(&r.source)
            .ok_or_else(|| format!("Source {} is not declared", r.source))?;
        select.push(format!(
            "  {} AS {}",
            col(from, alias, &r.column),
            q(&(naming.column)(s, &c.name))
        ));
    }
    let sql = format!(
        "-- Persisted join for source {}@{}: {} joined via {}.\n-- Generated by featlas from the spec; regenerate rather than edit.\nSELECT\n{}\nFROM {} AS b\n{}\n",
        s.id,
        s.version,
        base.id,
        j.relationships.join(", "),
        select.join(",\n"),
        (naming.table)(base)?,
        joins.join("\n")
    );
    Ok(JoinSql {
        source: s.id.clone(),
        sql,
        notes,
    })
}
