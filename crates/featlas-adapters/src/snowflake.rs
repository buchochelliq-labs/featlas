//! Snowflake Feature Store code for feature sets, feature tables and training sets.
//!
//! Snowflake's feature views keep partial aggregates ("tiles") per entity and block of time, and
//! put them together as of each requested time. What that computes was read from the source of
//! `snowflake-ml-python` 2.12.0 and is compared with the reference evaluator in
//! `python/tests/test_snowflake_code.py`, which runs Snowflake's own SQL in DuckDB. It has **not**
//! been run in a Snowflake account.
//!
//! * A window ends at the start of the block the requested time is in (`DATE_TRUNC`), so with the
//!   smallest block, one minute, a value is the spec's value as of the start of that minute. It
//!   never uses a row the spec would not, and is the spec's value for times on a whole minute.
//! * Windows are `[end - lookback, end)`, whole blocks only.
//! * SUM is 0 where there is no row or only nulls, and the latest value is a list without nulls.
//!   `features[].read` turns what Snowflake returns into the spec's value; the generated
//!   `read_features` applies it, and so must anything else that reads the feature views.
//!
//! Like `databricks::feature_views`, a feature is mapped only when that holds for it; the others
//! are listed with their reasons. This module writes text: no I/O, no credentials, no SDK. It is
//! not a deployable adapter yet: it has no capability assessment, so it is not in the registry.

use featlas_core::join::{join_select, JoinSql, Naming};
use featlas_core::model::*;
use featlas_core::plan::{FeaturePlan, Plan, SourceNode, Step};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const IMPLEMENTATION: &str = "dev.featlas:snowflake";
pub const VERSION: &str = "0.1.0";
/// The release whose behaviour the mapping follows. Tiled feature views need 1.24 or later.
pub const REQUIREMENT: &str = "snowflake-ml-python>=2.12.0";
/// The smallest block of time Snowflake keeps.
pub const GRANULARITY_SECONDS: i64 = 60;
/// How often Snowflake brings a feature view up to date, unless the caller says otherwise.
pub const REFRESH: &str = "1 hour";

/// Words that cannot be a bare name in Snowflake.
const RESERVED: &[&str] = &[
    "ACCOUNT",
    "ALL",
    "ALTER",
    "AND",
    "ANY",
    "AS",
    "BETWEEN",
    "BY",
    "CASE",
    "CAST",
    "CHECK",
    "COLUMN",
    "CONNECT",
    "CONNECTION",
    "CONSTRAINT",
    "CREATE",
    "CROSS",
    "CURRENT",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "CURRENT_USER",
    "DATABASE",
    "DELETE",
    "DISTINCT",
    "DROP",
    "ELSE",
    "EXISTS",
    "FALSE",
    "FOLLOWING",
    "FOR",
    "FROM",
    "FULL",
    "GRANT",
    "GROUP",
    "GSCLUSTER",
    "HAVING",
    "ILIKE",
    "IN",
    "INCREMENT",
    "INNER",
    "INSERT",
    "INTERSECT",
    "INTO",
    "IS",
    "ISSUE",
    "JOIN",
    "LATERAL",
    "LEFT",
    "LIKE",
    "LOCALTIME",
    "LOCALTIMESTAMP",
    "MINUS",
    "NATURAL",
    "NOT",
    "NULL",
    "OF",
    "ON",
    "OR",
    "ORDER",
    "ORGANIZATION",
    "QUALIFY",
    "REGEXP",
    "REVOKE",
    "RIGHT",
    "RLIKE",
    "ROW",
    "ROWS",
    "SAMPLE",
    "SCHEMA",
    "SELECT",
    "SET",
    "SOME",
    "START",
    "TABLE",
    "TABLESAMPLE",
    "THEN",
    "TO",
    "TRIGGER",
    "TRUE",
    "TRY_CAST",
    "UNION",
    "UNIQUE",
    "UPDATE",
    "USING",
    "VALUES",
    "VIEW",
    "WHEN",
    "WHENEVER",
    "WHERE",
    "WITH",
];

/// A name as Snowflake finds it. Snowflake keeps an unquoted name in capitals, which is how dbt
/// and most tools create tables, so a plain name in one case is left bare. A name in mixed case or
/// with other characters can only have been created quoted.
pub fn ident(name: &str) -> String {
    let plain = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let one_case = !(name.chars().any(|c| c.is_ascii_lowercase())
        && name.chars().any(|c| c.is_ascii_uppercase()));
    let upper = name.to_ascii_uppercase();
    match plain && one_case {
        true if RESERVED.contains(&upper.as_str()) => format!("\"{upper}\""),
        true => name.to_string(),
        false => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

/// A name made here, as Snowflake keeps it: capitals, digits and underscores.
fn made(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()) || RESERVED.contains(&s.as_str())
    {
        s.insert(0, '_');
    }
    s
}

pub fn table_name(loc: &Location) -> Result<String, String> {
    match loc {
        Location::Table {
            namespace, name, ..
        } if namespace.len() == 2 => Ok(format!(
            "{}.{}.{}",
            ident(&namespace[0]),
            ident(&namespace[1]),
            ident(name)
        )),
        _ => Err("Snowflake code needs a [database, schema] table location".into()),
    }
}

fn sql_type(t: LogicalType) -> &'static str {
    match t {
        LogicalType::Integer => "NUMBER(38, 0)",
        LogicalType::Number => "FLOAT",
        LogicalType::Boolean => "BOOLEAN",
        LogicalType::String => "VARCHAR",
        LogicalType::Timestamp => "TIMESTAMP_NTZ",
        LogicalType::Date => "DATE",
    }
}

fn sql_string(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''"))
}

fn literal(ty: LogicalType, v: &Value) -> String {
    let text = match v {
        Value::Null => "NULL".to_string(),
        Value::String(s) => sql_string(s),
        other => other.to_string(),
    };
    format!("CAST({text} AS {})", sql_type(ty))
}

/// A filter as SQL. Only what reads one row's own columns and cannot fail.
fn condition(
    e: &Expr,
    alias: &str,
    col: &dyn Fn(&str) -> String,
    depth: usize,
) -> Result<String, String> {
    if depth > 24 {
        return Err("the filter is nested too deeply".into());
    }
    Ok(match e {
        Expr::Literal { ty, value } => match (ty.as_str(), value) {
            ("null", _) => "NULL".into(),
            ("integer" | "number", Value::Number(n)) => n.to_string(),
            ("boolean", Value::Bool(b)) => b.to_string().to_uppercase(),
            ("string", Value::String(s)) => sql_string(s),
            ("timestamp", Value::String(s)) => format!(
                "CAST({} AS TIMESTAMP_NTZ)",
                sql_string(s.trim_end_matches('Z'))
            ),
            ("date", Value::String(s)) => format!("CAST({} AS DATE)", sql_string(s)),
            _ => {
                return Err(format!(
                    "the filter has a {ty} value Snowflake code is not written for"
                ))
            }
        },
        Expr::Column { input, column } if input == alias => col(column),
        Expr::Column { .. } | Expr::Feature { .. } => {
            return Err("the filter reads another input".into())
        }
        Expr::Call { operator, args } => {
            let a: Vec<String> = args
                .iter()
                .map(|x| condition(x, alias, col, depth + 1))
                .collect::<Result<_, _>>()?;
            let infix = |op: &str| format!("({})", a.join(&format!(" {op} ")));
            match operator {
                Operator::Equal => infix("="),
                Operator::NotEqual => infix("<>"),
                Operator::LessThan => infix("<"),
                Operator::LessOrEqual => infix("<="),
                Operator::GreaterThan => infix(">"),
                Operator::GreaterOrEqual => infix(">="),
                // With nothing in them that can fail, the order they are worked out in is no matter.
                Operator::And => infix("AND"),
                Operator::Or => infix("OR"),
                Operator::Not => format!("(NOT {})", a[0]),
                Operator::IsNull => format!("({} IS NULL)", a[0]),
                Operator::Coalesce if a.len() > 1 => format!("COALESCE({})", a.join(", ")),
                Operator::IfElse => format!("(CASE WHEN {} THEN {} ELSE {} END)", a[0], a[1], a[2]),
                other => {
                    return Err(format!(
                        "the filter uses {}, which can overflow or fail",
                        other.as_str()
                    ))
                }
            }
        }
    })
}

/// `7d`, `12h` or `90m`; `None` when it is not whole minutes.
fn interval(seconds: i64) -> Option<String> {
    match seconds {
        s if s % 86_400 == 0 => Some(format!("{}d", s / 86_400)),
        s if s % 3_600 == 0 => Some(format!("{}h", s / 3_600)),
        s if s % 60 == 0 => Some(format!("{}m", s / 60)),
        _ => None,
    }
}

/// What a feature's steps come down to.
struct Shape {
    alias: String,
    source: String,
    lookback: i64,
    filter: Option<Expr>,
    keys: Vec<GroupKey>,
    /// `Count`, `Sum`, `Avg`, `Min`, `Max`, `Last` or `First`, as the Databricks mapping names them.
    operator: &'static str,
    value: Option<String>,
}

fn shape(f: &FeaturePlan, plan: &Plan, reasons: &mut Vec<String>) -> Option<Shape> {
    let (mut src, mut lookback, mut filter, mut keys, mut function) =
        (None, None, None, None, None);
    for st in &f.steps {
        match st {
            Step::Reconstruct { alias, source, .. } => {
                if src.is_some() {
                    reasons.push("reads more than one input".into());
                }
                src = Some((alias.clone(), source.clone()));
            }
            Step::EventWindow {
                lookback_seconds,
                lower,
                upper,
                ..
            } => {
                if *lower != Boundary::Inclusive || *upper != Boundary::Exclusive {
                    reasons.push(
                        "the window is not [as_of - lookback, as_of), the only kind Snowflake has"
                            .into(),
                    );
                }
                lookback = Some(*lookback_seconds);
            }
            Step::Join { relationship, .. } => reasons.push(format!(
                "joins {relationship} while it is computed; join it into a feature table instead"
            )),
            Step::Filter { predicate } => filter = Some(predicate.clone()),
            Step::Group { keys: k } => keys = Some(k.clone()),
            Step::Aggregate {
                operation,
                value,
                nulls,
                ..
            } => {
                let op = match operation {
                    AggregateOp::Count => "Count",
                    AggregateOp::Sum => "Sum",
                    AggregateOp::Mean => "Avg",
                    AggregateOp::Min => "Min",
                    AggregateOp::Max => "Max",
                    AggregateOp::CountDistinct => {
                        reasons.push(
                            "counts distinct values, which Snowflake feature views only estimate"
                                .into(),
                        );
                        continue;
                    }
                };
                if op != "Count" && *nulls != NullPolicy::Ignore {
                    reasons.push(format!(
                        "null policy {nulls:?}: Snowflake feature views leave nulls out"
                    ));
                }
                function = Some((op, value.clone()));
            }
            Step::Lookup { value, order_by } => {
                let event_time = src
                    .as_ref()
                    .and_then(|(_, s)| plan.logical.sources.get(s))
                    .map(|s| s.event_time.as_str());
                match order_by.as_slice() {
                    [o] if Some(o.column.as_str()) == event_time => {
                        function = Some((
                            if o.direction == "desc" {
                                "Last"
                            } else {
                                "First"
                            },
                            Some(value.clone()),
                        ));
                    }
                    _ => reasons
                        .push("picks a row by something other than its event time alone".into()),
                }
            }
            Step::Recency { .. } => reasons
                .push("the time since the last row has no Snowflake feature view function".into()),
            Step::Expression { .. } => {
                reasons.push("is worked out from other features, not from a source".into())
            }
            Step::RequiresCapability { kind, .. } => {
                reasons.push(format!("{kind} has no Snowflake feature view form"))
            }
        }
    }
    let (alias, source) = src?;
    let (operator, value) = function?;
    let value = match (operator, value) {
        ("Count", _) => None,
        (_, Some(Expr::Column { input, column })) if input == alias => Some(column),
        _ => {
            reasons.push("the value is an expression, or comes from another input (only a plain column maps)".into());
            None
        }
    };
    if operator != "Count" && value.is_none() {
        return None;
    }
    Some(Shape {
        alias,
        source,
        lookback: lookback?,
        filter,
        keys: keys?,
        operator,
        value,
    })
}

fn source_reasons(sid: &str, s: &SourceNode, reasons: &mut Vec<String>) {
    if s.record_kind != "append_only" || s.tombstone.is_some() {
        reasons.push(format!("source {sid} is {} (rows are corrected or withdrawn later); feature views read rows as stored", s.record_kind));
    }
    if s.available_time != s.event_time {
        reasons.push(format!(
            "source {sid} becomes available at {}, but feature views go by event time {} only: rows that arrived later would be counted",
            s.available_time, s.event_time
        ));
    }
    if s.columns
        .iter()
        .find(|c| c.name == s.event_time)
        .map(|c| c.ty)
        != Some(LogicalType::Timestamp)
    {
        reasons.push(format!("the event time of {sid} is not a timestamp"));
    }
}

/// The mapping of a feature set onto Snowflake feature views, one per source and set of keys.
///
/// `features[]` has the fields of the Databricks mapping (`featlas.databricks.feature-views/v1`)
/// with filters in Snowflake SQL, plus `view` and `read`: which feature view holds it, and the
/// SQL that makes the spec's value from that view's columns.
pub fn feature_views(plan: &Plan, feature_set: &str) -> Result<Value, String> {
    let fs = plan
        .logical
        .feature_sets
        .iter()
        .find(|f| f.id == feature_set)
        .ok_or_else(|| format!("Feature set {feature_set} is not in the plan"))?;
    let target = plan
        .bindings
        .outputs
        .iter()
        .find(|t| t.feature_set == fs.id && t.version == fs.version)
        .ok_or("No output target for this feature set")?;
    let Location::Table {
        namespace: home, ..
    } = &target.location
    else {
        return Err("Snowflake code needs a [database, schema] output location".into());
    };
    if home.len() != 2 {
        return Err("Snowflake code needs a [database, schema] output location".into());
    }

    let mut features = Vec::new();
    let mut views: Vec<View> = Vec::new();
    for f in fs
        .features
        .iter()
        .filter(|f| fs.members.contains(&format!("{}@{}", f.id, f.version)))
    {
        let column = target
            .feature_mapping
            .iter()
            .find(|m| m.feature == f.id)
            .map(|m| m.column.clone())
            .unwrap_or_default();
        let mut reasons = Vec::new();
        let mut found = None;
        if let Some(sh) = shape(f, plan, &mut reasons) {
            let s = &plan.logical.sources[&sh.source];
            source_reasons(&sh.source, s, &mut reasons);
            let b = plan
                .bindings
                .sources
                .iter()
                .find(|b| b.source == sh.source)
                .ok_or_else(|| format!("{} unbound", sh.source))?;
            let phys = |c: &str| {
                b.column_mapping
                    .get(c)
                    .and_then(Value::as_str)
                    .unwrap_or(c)
                    .to_string()
            };
            let ty = |c: &str| s.columns.iter().find(|x| x.name == c).map(|x| x.ty);
            let (window, offset) = (interval(sh.lookback), interval(f.window_offset_seconds));
            if window.is_none() || offset.is_none() {
                reasons.push(
                    "the window is not a whole number of minutes, the smallest step Snowflake has"
                        .into(),
                );
            }
            if matches!(f.missingness.empty, EmptyPolicy::Error) {
                reasons
                    .push("must fail where there are no rows, which a feature view cannot".into());
            }
            let value_type = sh.value.as_deref().and_then(ty);
            if matches!(sh.operator, "Min" | "Max") && value_type == Some(LogicalType::Boolean) {
                reasons.push("Snowflake has no smallest or largest of true and false".into());
            }
            let filter = match &sh.filter {
                None => None,
                Some(e) => match condition(e, &sh.alias, &|c| ident(&phys(c)), 0) {
                    Ok(sql) => Some(sql),
                    Err(why) => {
                        reasons.push(why);
                        None
                    }
                },
            };
            let Location::Table {
                namespace, name, ..
            } = &b.location
            else {
                return Err(format!("{} is not bound to a table", sh.source));
            };
            if reasons.is_empty() {
                found = Some(Found {
                    window: window.unwrap_or_default(),
                    offset: offset.filter(|_| f.window_offset_seconds > 0),
                    value: sh
                        .value
                        .as_deref()
                        .map(|c| (phys(c), value_type.unwrap_or(LogicalType::String))),
                    source: json!({"catalog_name": namespace.first(), "schema_name": namespace.get(1), "table_name": name, "filter_condition": filter}),
                    table: table_name(&b.location)?,
                    time: phys(&s.event_time),
                    keys: sh
                        .keys
                        .iter()
                        .map(|k| (k.entity_key.clone(), phys(&k.column)))
                        .collect(),
                    lookback: sh.lookback,
                    operator: sh.operator,
                });
            }
        } else if reasons.is_empty() {
            reasons
                .push("is not one total, count or latest value over a window of one source".into());
        }
        reasons.sort();
        reasons.dedup();
        let mut assumptions = Vec::new();
        let (mut definition, mut view, mut read) = (Value::Null, Value::Null, Value::Null);
        if let Some(x) = found {
            if matches!(x.operator, "Last" | "First") {
                assumptions.push("Two rows at the same latest time: the spec fails the run, Snowflake picks one. Equal when times are unique per entity.");
            }
            definition = json!({
                "name": column,
                "source": x.source,
                "entity": x.keys.iter().map(|(_, c)| c).collect::<Vec<_>>(),
                "timeseries_column": x.time,
                "function": {"operator": x.operator, "input": x.value.as_ref().map(|(c, _)| c)},
                "time_window": {"type": "rolling", "window_duration_seconds": x.lookback, "offset_seconds": f.window_offset_seconds, "ends_at": "start_of_minute"},
                "empty_window": match &f.missingness.empty {
                    EmptyPolicy::Value { value } => json!({"spec": "value", "value": value}),
                    _ => json!({"spec": "null"}),
                },
            });
            let at = views
                .iter()
                .position(|v| v.table == x.table && v.time == x.time && v.keys == x.keys)
                .unwrap_or_else(|| {
                    views.push(View {
                        table: x.table.clone(),
                        time: x.time.clone(),
                        keys: x.keys.clone(),
                        ..View::default()
                    });
                    views.len() - 1
                });
            read = json!(views[at].add(&made(&column), &x, &f.missingness.empty, f.output.ty));
            view = json!(at);
        }
        features.push(json!({
            "feature": f.id, "version": f.version, "column": column,
            "api": if reasons.is_empty() { "feature_views" } else { "none" },
            "reasons": reasons, "assumptions": assumptions, "definition": definition, "view": view, "read": read,
        }));
    }
    let name = made(&fs.id);
    let views: Vec<Value> = views
        .iter()
        .enumerate()
        .map(|(i, v)| {
            json!({
                "name": if views.len() == 1 { name.clone() } else { format!("{name}_{}", i + 1) },
                "keys": v.keys.iter().map(|(k, _)| made(k)).collect::<Vec<_>>(),
                "source_sql": v.sql(),
                "features": v.features,
            })
        })
        .collect();
    Ok(json!({
        "schema": "featlas.snowflake.feature-views/v1",
        "generator": format!("{IMPLEMENTATION}@{VERSION}"),
        "plan_digest": plan.plan_digest,
        "feature_set": fs.id, "feature_set_version": fs.version,
        "entity": fs.population.entity,
        "target": {"catalog_name": home[0], "schema_name": home[1]},
        "timing": "Every value is as of the start of the minute asked for, the smallest step Snowflake has.",
        "not_represented": ["feature states (ok/empty/insufficient_history/source_unavailable)", "quality checks and policies", "availability-time (as-known) reconstruction", "publication identity and observed published_at"],
        "views": views,
        "features": features,
    }))
}

struct Found {
    window: String,
    offset: Option<String>,
    value: Option<(String, LogicalType)>,
    source: Value,
    table: String,
    time: String,
    keys: Vec<(String, String)>,
    lookback: i64,
    operator: &'static str,
}

/// One feature view being put together: the columns its query needs and what is computed of them.
#[derive(Default)]
struct View {
    table: String,
    time: String,
    /// `(entity key, physical column)`.
    keys: Vec<(String, String)>,
    /// `(name, SQL)` of each column the query prepares.
    inputs: Vec<(String, String)>,
    /// `Feature.<call>` lines: `{call, column, window, offset, name}`.
    features: Vec<Value>,
}

/// `name`, or `name` with the first number that makes it free.
fn free(name: &str, taken: impl Fn(&str) -> bool) -> String {
    std::iter::once(name.to_string())
        .chain((2..).map(|i| format!("{name}_{i}")))
        .find(|n| !taken(n))
        .expect("numbered names never run out")
}

/// The event time in a feature view's query.
const TIME: &str = "FEATURE_EVENT_AT";

impl View {
    /// The query's column for `sql`, shared by every feature that needs the same.
    fn input(&mut self, name: &str, sql: String) -> String {
        if let Some((n, _)) = self.inputs.iter().find(|(_, s)| *s == sql) {
            return n.clone();
        }
        let name = free(name, |n| {
            n == TIME
                || self.inputs.iter().any(|(i, _)| i == n)
                || self.keys.iter().any(|(k, _)| made(k) == n)
        });
        self.inputs.push((name.clone(), sql));
        name
    }

    fn feature(&mut self, call: &str, column: &str, x: &Found, name: String) -> String {
        // The last two are Snowflake's own names in the queries it makes.
        let name = free(&name, |n| {
            self.features.iter().any(|f| f["name"] == n)
                || self.keys.iter().any(|(k, _)| made(k) == n)
                || n == TIME
                || n == "TILE_START"
                || n == "TILE_BOUNDARY"
        });
        self.features.push(json!({"call": call, "column": column, "window": x.window, "offset": x.offset, "name": name}));
        name
    }

    /// Adds one feature, and returns the SQL that reads the spec's value from the view.
    fn add(&mut self, name: &str, x: &Found, empty: &EmptyPolicy, output: LogicalType) -> String {
        let filter = x.source["filter_condition"].as_str().map(str::to_string);
        let when = |sql: String| match &filter {
            Some(f) => format!("CASE WHEN {f} THEN {sql} END"),
            None => sql,
        };
        let counted = when("1".into());
        let empty = match empty {
            EmptyPolicy::Value { value } => Some(value).filter(|v| !v.is_null()),
            _ => None,
        };
        let typed = |sql: String| format!("CAST({sql} AS {})", sql_type(output));
        if x.operator == "Count" {
            let c = self.input("COUNTED_ROW", counted);
            let raw = self.feature("count", &c, x, name.to_string());
            return match empty {
                Some(v) if v.as_f64() == Some(0.0) => typed(raw),
                other => format!(
                    "CASE WHEN {raw} = 0 THEN {} ELSE {} END",
                    literal(output, other.unwrap_or(&Value::Null)),
                    typed(raw.clone())
                ),
            };
        }
        let (column, ty) = x.value.clone().expect("everything but a count has a value");
        let base = made(&column);
        // Numbers are added up as the spec's double, not in the column's own decimal places.
        let value = if ty == LogicalType::Number {
            format!("CAST({} AS FLOAT)", ident(&column))
        } else {
            ident(&column)
        };
        let raw = match x.operator {
            "Last" | "First" => {
                // Wrapped, or Snowflake would pass over a latest value that is null.
                let c = self.input(
                    &format!("{base}_KEPT"),
                    when(format!("OBJECT_CONSTRUCT_KEEP_NULL('v', {value})")),
                );
                let call = if x.operator == "Last" {
                    "last_n"
                } else {
                    "first_n"
                };
                let list = self.feature(call, &c, x, format!("{name}_LIST"));
                typed(format!("{list}[0]:v"))
            }
            op => {
                let c = self.input(&base, when(value));
                let raw = self.feature(&op.to_lowercase(), &c, x, name.to_string());
                match op {
                    // 0 where every value is null, which the spec leaves empty.
                    "Sum" => {
                        let n = self.feature("count", &c, x, format!("{name}_VALUES"));
                        format!("CASE WHEN {n} > 0 THEN {} END", typed(raw))
                    }
                    _ => typed(raw),
                }
            }
        };
        match empty {
            // No row at all, which is not the same as a row without a value.
            Some(v) => {
                let c = self.input("COUNTED_ROW", counted);
                let n = self.feature("count", &c, x, format!("{name}_ROWS"));
                format!(
                    "CASE WHEN {n} = 0 THEN {} ELSE {raw} END",
                    literal(output, v)
                )
            }
            None => raw,
        }
    }

    fn sql(&self) -> String {
        let columns: Vec<String> = self
            .keys
            .iter()
            .map(|(k, c)| (ident(c), made(k)))
            .chain([(ident(&self.time), TIME.to_string())])
            .chain(self.inputs.iter().map(|(n, sql)| (sql.clone(), n.clone())))
            .map(|(sql, name)| format!("  {sql} AS {name}"))
            .collect();
        format!("SELECT\n{}\nFROM {}", columns.join(",\n"), self.table)
    }
}

fn py(s: &str) -> String {
    serde_json::to_string(s).expect("string serialises")
}

fn list<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v[key].as_array().into_iter().flatten()
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

/// The version a feature view is registered under: letters, digits and underscores.
fn view_version(version: &str) -> String {
    format!("V{}", made(version).trim_start_matches('_'))
}

/// `create_features.py` for one feature set's mapping.
pub fn render(mapping: &Value) -> Result<String, String> {
    let mut out = format!(
        "# Generated by {} from plan {}. Do not edit: regenerate from the spec.\n\
         # Snowflake feature views for feature set {}@{}. Needs {REQUIREMENT}.\n#\n\
         # create_features() creates objects in Snowflake, and keeping them up to date uses the store's\n\
         # warehouse: run it only with authorization. Importing this module does nothing.\n#\n\
         # {} A value never uses\n# later rows, and equals the spec's for times on a whole minute.\n\
         # Read values with read_features(): Snowflake returns 0 for a total of nothing, and lists for\n\
         # latest values. See feature_views.json.\n# Not represented by feature views: {}.\n\n",
        text(mapping, "generator"),
        text(mapping, "plan_digest"),
        text(mapping, "feature_set"),
        text(mapping, "feature_set_version"),
        text(mapping, "timing"),
        list(mapping, "not_represented").filter_map(Value::as_str).collect::<Vec<_>>().join("; "),
    );
    let views: Vec<&Value> = list(mapping, "views").collect();
    let mapped: Vec<&Value> = list(mapping, "features")
        .filter(|f| f["api"] == "feature_views")
        .collect();
    if !views.is_empty() {
        out.push_str("from snowflake.ml.feature_store import Entity, Feature, FeatureView\n\n");
        out.push_str(&format!(
            "VERSION = {}\n",
            py(&view_version(text(mapping, "feature_set_version")))
        ));
        out.push_str(&format!(
            "REFRESH = {}  # how often Snowflake brings the feature views up to date\n",
            py(REFRESH)
        ));
        out.push_str("GRANULARITY = \"1m\"  # changing this changes the values: see above\n\n");
        out.push_str(
            "# The spec's value of each feature, from what Snowflake returns.\nREAD = {\n",
        );
        for f in &mapped {
            out.push_str(&format!(
                "    {}: {},\n",
                py(text(f, "column")),
                py(&format!(
                    "{} AS {}",
                    text(f, "read"),
                    ident(text(f, "column"))
                ))
            ));
        }
        out.push_str("}\n\n\n");
        out.push_str(
            "def read_features(df, columns=None, keep=()):\n    \"\"\"df with each feature as the spec defines it, after the columns in keep.\"\"\"\n    \
             names = list(READ if columns is None else columns)\n    return df.select_expr(*keep, *[READ[c] for c in names])\n\n\n",
        );
    }
    out.push_str("def create_features(session, fs, refresh_freq=None, overwrite=False):\n");
    out.push_str("    \"\"\"Register the feature views in the FeatureStore fs; returns {name: FeatureView}.\"\"\"\n    views = {}\n");
    for v in &views {
        let keys: Vec<String> = list(v, "keys").filter_map(Value::as_str).map(py).collect();
        out.push_str(&format!(
            "    entity = Entity(name={}, join_keys=[{}])\n    fs.register_entity(entity)\n",
            py(&made(text(mapping, "entity"))),
            keys.join(", ")
        ));
        out.push_str(&format!("    views[{}] = fs.register_feature_view(\n        FeatureView(\n            name={},\n            entities=[entity],\n", py(text(v, "name")), py(text(v, "name"))));
        out.push_str(&format!("            feature_df=session.sql(\n                \"\"\"\n{}\n\"\"\"\n            ),\n", text(v, "source_sql").replace('\\', "\\\\").replace("\"\"\"", "\\\"\\\"\\\"")));
        out.push_str(&format!("            timestamp_col={},\n            refresh_freq=refresh_freq or REFRESH,\n            feature_granularity=GRANULARITY,\n            features=[\n", py(TIME)));
        for f in list(v, "features") {
            let call = text(f, "call");
            let n = if call.ends_with("_n") { ", n=1" } else { "" };
            let offset = f["offset"]
                .as_str()
                .map(|o| format!(", offset={}", py(o)))
                .unwrap_or_default();
            out.push_str(&format!(
                "                Feature.{call}({}, {}{n}{offset}).alias({}),\n",
                py(text(f, "column")),
                py(text(f, "window")),
                py(text(f, "name"))
            ));
        }
        out.push_str(
            "            ],\n        ),\n        VERSION,\n        overwrite=overwrite,\n    )\n",
        );
    }
    out.push_str("    return views\n");
    let unmapped: Vec<&Value> = list(mapping, "features")
        .filter(|f| f["api"] != "feature_views")
        .collect();
    if !unmapped.is_empty() {
        out.push_str("\n\n# Not generated, because a Snowflake feature view would not give the spec's value:\n");
        for f in unmapped {
            out.push_str(&format!(
                "#   {}@{}:\n",
                text(f, "feature"),
                text(f, "version")
            ));
            for r in list(f, "reasons").filter_map(Value::as_str) {
                out.push_str(&format!("#     - {}\n", r.replace('\n', " ")));
            }
        }
    }
    Ok(out)
}

/// The join SELECT for persisted-join source `source`, in Snowflake SQL.
pub fn persisted_join_sql(p: &Project, d: &Deployment, source: &str) -> Result<JoinSql, String> {
    let bound = |s: &Source| d.source_bindings.iter().find(|b| b.source == s.id);
    join_select(
        p,
        source,
        &Naming {
            table: &|s| {
                bound(s)
                    .ok_or_else(|| format!("source {} has no binding in deployment {}", s.id, d.id))
                    .and_then(|b| table_name(&b.location))
            },
            column: &|s, c| {
                bound(s)
                    .and_then(|b| b.column_mapping.get(c))
                    .and_then(Value::as_str)
                    .unwrap_or(c)
                    .to_string()
            },
            quote: &ident,
        },
    )
}

/// Code for one training set over the feature views of `mappings` ([`feature_views`]).
/// Returns `(report, Python when every feature maps)`.
pub fn training_set(
    p: &Project,
    d: &Deployment,
    plan: &Plan,
    ts: &TrainingSet,
    mappings: &[&Value],
) -> (Value, Option<String>) {
    let mut reasons: BTreeSet<String> = BTreeSet::new();
    // The columns to read, and the feature views they are in.
    let mut read: Vec<(&str, &str)> = Vec::new();
    let mut needed: Vec<(&str, &Value)> = Vec::new();
    let mut names: BTreeSet<String> = ts
        .spine
        .entity_keys
        .iter()
        .map(|k| made(&k.entity_key))
        .collect();
    for f in &ts.features {
        if let Some(msg) = featlas_core::drafts::refusal(p, &f.feature) {
            reasons.insert(msg);
            continue;
        }
        let Some((m, x)) = mappings.iter().find_map(|m| {
            list(m, "features")
                .find(|x| x["feature"] == f.feature.as_str())
                .map(|x| (m, x))
        }) else {
            reasons.insert(format!(
                "{} is not in a feature set of deployment {}",
                f.feature, d.id
            ));
            continue;
        };
        if x["api"] != "feature_views" {
            let why: Vec<&str> = list(x, "reasons").filter_map(Value::as_str).collect();
            reasons.insert(format!(
                "{} is not a feature view ({})",
                f.feature,
                why.join("; ")
            ));
            continue;
        }
        let view = &m["views"][x["view"].as_u64().unwrap_or_default() as usize];
        for k in list(view, "keys").filter_map(Value::as_str) {
            if !ts
                .spine
                .entity_keys
                .iter()
                .any(|s| made(&s.entity_key) == k)
            {
                reasons.insert(format!(
                    "the spine has no {k}, which {} is kept by",
                    f.feature
                ));
            }
        }
        if !needed
            .iter()
            .any(|(set, v)| *set == text(m, "feature_set") && v["name"] == view["name"])
        {
            for n in list(view, "features").map(|f| text(f, "name")) {
                if !names.insert(n.to_string()) {
                    reasons.insert(format!("two of the feature views it reads have a column {n}; give the features different columns"));
                }
            }
            needed.push((text(m, "feature_set"), view));
        }
        read.push((text(x, "column"), text(x, "read")));
    }
    let time = ts.spine.timestamp_column.as_deref();
    if time.is_none() {
        reasons.insert("the spine has no timestamp column, so features could not be read as of each row's time".into());
    }
    let bound = d
        .source_bindings
        .iter()
        .find(|b| b.source == ts.spine.source);
    let table = match bound.map(|b| table_name(&b.location)) {
        Some(Ok(t)) => t,
        _ => {
            reasons.insert(format!(
                "spine source {} has no table in deployment {}",
                ts.spine.source, d.id
            ));
            String::new()
        }
    };
    let physical = |c: &str| {
        ident(
            bound
                .and_then(|b| b.column_mapping.get(c))
                .and_then(Value::as_str)
                .unwrap_or(c),
        )
    };
    let mut select: Vec<String> = ts
        .spine
        .entity_keys
        .iter()
        .map(|k| format!("  {} AS {}", physical(&k.column), made(&k.entity_key)))
        .collect();
    let mut keep: Vec<String> = ts
        .spine
        .entity_keys
        .iter()
        .map(|k| made(&k.entity_key))
        .collect();
    let mut labels = Vec::new();
    let as_of = made(time.unwrap_or_default());
    for c in time
        .into_iter()
        .chain(ts.spine.labels.iter().map(String::as_str))
    {
        let name = made(c);
        if !names.insert(name.clone()) {
            reasons.insert(format!(
                "column {c} of the spine has the name of a key or a feature"
            ));
        }
        select.push(format!("  {} AS {name}", physical(c)));
        keep.push(name.clone());
        if Some(c) != time {
            labels.push(name);
        }
    }
    let mut out_names = BTreeSet::new();
    for (column, _) in &read {
        if !out_names.insert(column.to_uppercase()) || keep.contains(&column.to_uppercase()) {
            reasons.insert(format!("two columns would be named {column}"));
        }
    }
    let mut report = json!({
        "schema": "featlas.snowflake.training-set/v1", "generator": format!("{IMPLEMENTATION}@{VERSION}"), "plan_digest": plan.plan_digest,
        "training_set": ts.id, "version": ts.version,
        "features": ts.features.iter().map(|f| &f.feature).collect::<Vec<_>>(),
        "timing": "Every value is as of the start of the minute of its row's time.",
        "reasons": reasons,
    });
    if !reasons.is_empty() {
        return (report, None);
    }
    let strings = |v: &[String]| v.iter().map(|s| py(s)).collect::<Vec<_>>().join(", ");
    let mut code = format!(
        "# Generated by {IMPLEMENTATION}@{VERSION} from plan {}. Do not edit: regenerate from the spec.\n\
         # Snowflake training set {}@{}: every feature as of the start of the minute of each row's {}.\n\
         # A value never uses rows from after its row's time. Needs {REQUIREMENT}.\n\n\
         # The feature views it reads, as create_features() names them.\nVIEWS = [{}]\n",
        plan.plan_digest,
        ts.id,
        ts.version,
        time.unwrap_or_default(),
        needed.iter().map(|(_, v)| py(text(v, "name"))).collect::<Vec<_>>().join(", "),
    );
    code.push_str(&format!(
        "SPINE = \"\"\"\nSELECT\n{}\nFROM {table}\n\"\"\"\n",
        select.join(",\n")
    ));
    code.push_str(&format!("KEEP = [{}]\nREAD = [\n", strings(&keep)));
    for (column, sql) in &read {
        code.push_str(&format!(
            "    {},\n",
            py(&format!("{sql} AS {}", ident(column)))
        ));
    }
    code.push_str(&format!(
        "]\n\n\ndef create_training_set(session, fs, features):\n    \
         \"\"\"features: {{name: FeatureView}}, from create_features() of each feature set. Returns a DataFrame.\"\"\"\n    \
         rows = fs.generate_training_set(\n        spine_df=session.sql(SPINE),\n        features=[features[v] for v in VIEWS],\n        \
         spine_timestamp_col={},\n        spine_label_cols={},\n        join_method=\"cte\",  # the only one for windows\n    )\n    \
         return rows.select_expr(*KEEP, *READ)\n",
        py(&as_of),
        if labels.is_empty() { "None".to_string() } else { format!("[{}]", strings(&labels)) },
    ));
    report["file"] = json!(format!("snowflake/training_sets/{}.py", ts.id));
    (report, Some(code))
}

/// Every view name must be its own within a schema, as Snowflake keeps them in capitals.
pub fn same_names(mappings: &[&Value]) -> Option<String> {
    let mut seen: BTreeMap<String, &str> = BTreeMap::new();
    for m in mappings {
        for v in list(m, "views") {
            let at = format!(
                "{}.{}.{}",
                text(&m["target"], "catalog_name"),
                text(&m["target"], "schema_name"),
                text(v, "name")
            )
            .to_uppercase();
            if let Some(other) = seen.insert(at.clone(), text(m, "feature_set")) {
                return Some(format!(
                    "feature sets {other} and {} would both create {at}; rename one",
                    text(m, "feature_set")
                ));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_names_in_one_case_stay_bare() {
        assert_eq!(ident("customer_orders"), "customer_orders");
        assert_eq!(ident("CUSTOMER_ORDERS"), "CUSTOMER_ORDERS");
        assert_eq!(ident("CustomerOrders"), "\"CustomerOrders\"");
        assert_eq!(ident("customer orders"), "\"customer orders\"");
        assert_eq!(ident("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(ident("2024_orders"), "\"2024_orders\"");
        // As Snowflake keeps it: in capitals.
        assert_eq!(ident("order"), "\"ORDER\"");
        assert_eq!(made("customer.orders 7d"), "CUSTOMER_ORDERS_7D");
        assert_eq!(made("7d"), "_7D");
    }

    #[test]
    fn windows_are_whole_minutes() {
        assert_eq!(interval(604_800).as_deref(), Some("7d"));
        assert_eq!(interval(129_600).as_deref(), Some("36h"));
        assert_eq!(interval(5_400).as_deref(), Some("90m"));
        assert_eq!(interval(90), None);
    }

    #[test]
    fn text_in_a_filter_cannot_end_it() {
        assert_eq!(sql_string("it's \\ 'x"), "'it''s \\\\ ''x'");
    }

    #[test]
    fn versions_and_numbered_names() {
        assert_eq!(view_version("1.0.0"), "V1_0_0");
        assert_eq!(view_version("1.0.0-rc.1"), "V1_0_0_RC_1");
        assert_eq!(free("A", |n| n == "A" || n == "A_2"), "A_3");
    }
}
