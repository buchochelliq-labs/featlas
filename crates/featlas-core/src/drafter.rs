//! The reverse-engineering drafter, ported from Python `featlas_reverse.draft` into the core.
//!
//! The drafter turns recovered objects (`crate::recovered`) into spec objects and records every
//! default it takes (assumptions) and every gap it cannot fill (questions). This module holds the
//! parts ported so far; Python's `draft.py` calls them through the bindings, so the existing
//! reverse-engineering tests and the committed drafted example check that both agree:
//!
//! * names: [`ident`], [`table_parts`]; types: [`logical_type`];
//! * the report: [`Report`] and [`decide`];
//! * sources: [`source_columns`] and [`source`].
//!
//! Still in Python (see `docs/FIT_FOR_PURPOSE.md`): the orchestration in `draft_spec`
//! (population and availability decisions, dimension joins to relationships, features from
//! query outputs, the feature set, consumer, acceptance suite and deployment).

use crate::model::LogicalType;
use crate::recovered::RecoveredTable;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

/// A spec identifier from any name: lower case, runs of other characters become `_`, and a
/// leading non-letter gets an `x_` prefix.
pub fn ident(s: &str) -> String {
    let lower = s.to_lowercase();
    let mut out = String::new();
    let mut gap = false;
    for ch in lower.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' {
            if gap {
                out.push('_');
                gap = false;
            }
            out.push(ch);
        } else {
            gap = true;
        }
    }
    if gap {
        out.push('_');
    }
    let t = out.trim_matches('_').to_string();
    if t.starts_with(|c: char| c.is_ascii_lowercase()) {
        t
    } else {
        format!("x_{t}")
    }
}

/// `catalog.schema.table` -> (`[catalog, schema]`, `table`).
pub fn table_parts(fq: &str) -> (Vec<String>, String) {
    let mut parts: Vec<String> = fq.split('.').map(str::to_string).collect();
    let name = parts.pop().unwrap_or_default();
    (parts, name)
}

/// The logical type of a SQL platform type name (`bigint`, `decimal(p,s)`, `timestamp`, ...).
pub fn logical_type(platform_type: &str) -> Result<LogicalType, String> {
    let t = platform_type.trim().to_lowercase();
    let ty = match t.as_str() {
        "bigint" | "int" | "integer" | "smallint" | "tinyint" | "long" | "short" | "byte" => LogicalType::Integer,
        "double" | "float" | "real" => LogicalType::Number,
        "boolean" => LogicalType::Boolean,
        "date" => LogicalType::Date,
        _ if t.starts_with("decimal") => {
            // decimal(p, 0) is an integer; any other decimal is a number.
            let scale_zero = t
                .strip_prefix("decimal(")
                .and_then(|r| r.split_once(')'))
                .and_then(|(inner, _)| inner.split_once(','))
                .is_some_and(|(p, s)| p.trim().chars().all(|c| c.is_ascii_digit()) && !p.trim().is_empty() && s.trim() == "0");
            if scale_zero {
                LogicalType::Integer
            } else {
                LogicalType::Number
            }
        }
        _ if matches!(t.as_str(), "string" | "varchar" | "char") || t.starts_with("varchar") || t.starts_with("char") => LogicalType::String,
        _ if t.starts_with("timestamp") => LogicalType::Timestamp,
        _ => return Err(format!("No logical type for {platform_type:?} (arrays, maps and structs are not feature types)")),
    };
    Ok(ty)
}

/// Assumptions (defaults taken), questions (gaps) and unsupported constructs of one draft.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Report {
    pub assumptions: Vec<Value>,
    pub questions: Vec<Value>,
    pub unsupported: Vec<Value>,
    pub mapping: Map<String, Value>,
}

impl Report {
    pub fn assume(&mut self, key: &str, value: Value, why: &str) -> Value {
        self.assumptions
            .push(json!({"decision": key, "value": value, "why": why}));
        value
    }
    pub fn ask(&mut self, key: &str, question: &str, options: Vec<Value>, blocking: bool) {
        self.questions.push(json!({"decision": key, "question": question, "options": options, "blocking": blocking}));
    }
}

/// The decision at dotted `path`, or `default` recorded as an assumption.
pub fn decide(
    decisions: &Value,
    path: &str,
    default: Value,
    why: &str,
    report: &mut Report,
) -> Value {
    let mut cur = decisions;
    for p in path.split('.') {
        match cur.get(p) {
            Some(v) if cur.is_object() => cur = v,
            _ => return report.assume(path, default, why),
        }
    }
    cur.clone()
}

/// Spec columns for the `used` columns of a table, in the table's order.
pub fn source_columns(
    desc: &RecoveredTable,
    used: &BTreeSet<String>,
) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for c in desc.columns.iter().filter(|c| used.contains(&c.name)) {
        let description = if c.comment.is_empty() {
            format!(
                "{}.{} (no column comment in the source table; review).",
                desc.table, c.name
            )
        } else {
            c.comment.clone()
        };
        out.push(json!({
            "name": c.name,
            "type": logical_type(&c.ty)?.as_str(),
            "description": description,
            "nullable": c.nullable,
            "unit": c.tags.get("unit").cloned().unwrap_or(Value::Null),
            "classification": c.tags.get("classification").cloned().unwrap_or_else(|| json!("internal")),
        }));
    }
    Ok(out)
}

/// What the drafter decided about one source table.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct SourceRequest {
    pub sid: String,
    pub table: RecoveredTable,
    pub used: Vec<String>,
    pub event_time: String,
    pub available: String,
    pub primary_key: Vec<String>,
    pub earliest: String,
    pub owner: String,
}

/// A spec source for a recovered table: append-only, rows rejected on duplicate keys, external
/// completeness evidence, one-year retention, and text origins naming the physical columns.
pub fn source(r: &SourceRequest) -> Result<Value, String> {
    let mut used: BTreeSet<String> = r.used.iter().cloned().collect();
    used.insert(r.event_time.clone());
    used.insert(r.available.clone());
    used.extend(r.primary_key.iter().cloned());
    let cols = source_columns(&r.table, &used)?;
    let d = &r.table;
    let upstream: Vec<Value> = cols
        .iter()
        .map(|c| json!({"column": c["name"], "origin": format!("{}.{}", d.table, c["name"].as_str().unwrap_or_default()), "description": c["description"]}))
        .collect();
    Ok(json!({
        "id": r.sid,
        "version": "1.0.0",
        "name": d.table,
        "description": d.comment.clone().filter(|c| !c.is_empty()).unwrap_or_else(|| format!("Reverse-engineered binding of {}.", d.table)),
        "owner": d.owner.clone().filter(|o| !o.is_empty()).unwrap_or_else(|| r.owner.clone()),
        "columns": cols,
        "primary_key": r.primary_key,
        "record_semantics": {"kind": "append_only", "duplicate_policy": "reject", "logical_key": r.primary_key},
        "time": {"event_time": r.event_time, "available_time": r.available, "timezone": "UTC"},
        "quality": {
            "null_key_policy": "reject",
            "invalid_row_policy": "reject",
            "max_lateness_seconds": 86400,
            "completeness": {"mode": "external_status", "description": "Completeness must be supplied by a source-status observation; an empty table proves no coverage."},
        },
        "retention": {"raw_seconds": 31536000, "revision_history_seconds": 31536000, "earliest_reproducible_at": r.earliest},
        "lineage": {
            "description": format!("Physical table {} read by the legacy feature code.", d.table),
            "code": null,
            "upstream_columns": upstream,
        },
    }))
}
