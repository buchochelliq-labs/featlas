//! Recovered objects (`featlas.recovered/v1`): the tool-neutral JSON that reverse-engineering
//! extractors produce and the drafter reads.
//!
//! Extractors are pluggable and may be written in any language (the SQL extractor is Python's
//! `featlas_reverse`, built on sqlglot). They report what they found in existing work, without
//! deciding how it maps to the spec: tables, queries that build feature tables, feature views,
//! training sets, plus the decisions a person supplied and the constructs they could not read.
//! Every recovered object may say where it came from (`imported_from`). The JSON Schema is
//! generated from these types and published at `spec/fe-atlas-0.3.0/recovered-objects.schema.json`.

use crate::diag::{Diagnostic, Stage};
use crate::model::ImportedFrom;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const FORMAT: &str = "featlas.recovered/v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Recovered {
    /// Always `featlas.recovered/v1`.
    pub format: String,
    pub extractor: Extractor,
    /// The existing feature table being reverse-engineered, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<RecoveredTable>,
    /// Tables read (sources, dimensions, spines).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tables: Vec<RecoveredTable>,
    /// Queries that build feature tables (aggregations, windows, joins).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queries: Vec<RecoveredQuery>,
    /// Feature view definitions (for example from feature-store client code or a workspace).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub feature_views: Vec<RecoveredFeatureView>,
    /// Training set definitions (from client code or features logged with a model).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub training_sets: Vec<RecoveredTrainingSet>,
    /// Answers a person gave to the drafter's questions (free-form, by dotted path).
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub decisions: Map<String, Value>,
    /// Constructs the extractor saw but could not read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsupported: Vec<Unsupported>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Extractor {
    pub name: String,
    pub version: String,
}

/// A table description (`featlas.table-description/v1`, as `featlas_reverse.describe` writes).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoveredTable {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Fully qualified physical name.
    pub table: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default)]
    pub primary_key: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeseries_key: Option<String>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub properties: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub tags: Map<String, Value>,
    pub columns: Vec<RecoveredColumn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_from: Option<ImportedFrom>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoveredColumn {
    pub name: String,
    /// Platform type name (`bigint`, `decimal(18,2)`, `timestamp`, ...).
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default = "yes")]
    pub nullable: bool,
    #[serde(default)]
    pub comment: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub tags: Map<String, Value>,
}

fn yes() -> bool {
    true
}

/// A query that builds a feature table, as the SQL extractor analysed it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoveredQuery {
    pub sql: String,
    pub dialect: String,
    /// SQL alias -> fully qualified table.
    pub tables: Map<String, Value>,
    pub fact_alias: String,
    /// Joins as the extractor read them (alias, table, kind, on, translatable, valid_time).
    #[serde(default)]
    pub joins: Vec<Value>,
    /// (alias, column) pairs of GROUP BY.
    #[serde(default)]
    pub group_by: Vec<(String, String)>,
    #[serde(default)]
    pub window: Option<RecoveredWindow>,
    /// Shared WHERE conjuncts as spec expressions.
    #[serde(default)]
    pub filters: Vec<Value>,
    pub outputs: Vec<RecoveredOutput>,
    #[serde(default)]
    pub unsupported: Vec<Unsupported>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_from: Option<ImportedFrom>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoveredWindow {
    pub alias: String,
    pub event_column: String,
    pub lookback_seconds: Option<i64>,
    pub lower: String,
    pub upper: String,
    pub anchor: String,
}

/// One output column of a query: a key, the as-of column, an aggregate, recency, lookup or a
/// derived expression.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoveredOutput {
    pub name: String,
    pub kind: String,
    pub sql: String,
    #[serde(default)]
    pub operation: Option<String>,
    #[serde(default)]
    pub input: Option<String>,
    #[serde(default)]
    pub value: Option<Value>,
    #[serde(default)]
    pub filter: Option<Value>,
    #[serde(default)]
    pub expression: Option<Value>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub columns: Vec<(String, String)>,
    #[serde(default)]
    pub coalesce_zero: bool,
    #[serde(default)]
    pub filter_sql: Option<String>,
    #[serde(default)]
    pub window: Option<RecoveredWindow>,
    #[serde(default)]
    pub event_column: Option<String>,
    #[serde(default)]
    pub order_by: Option<Vec<Value>>,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// A feature view definition, platform-neutral.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoveredFeatureView {
    pub name: String,
    pub source_table: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_condition: Option<String>,
    pub entity: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeseries_column: Option<String>,
    /// Aggregation or selection (`Sum`, `Count`, `Last`, `ColumnSelection`, ...).
    pub function: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_seconds: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_from: Option<ImportedFrom>,
}

/// A training set definition, platform-neutral.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoveredTrainingSet {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub spine_table: String,
    pub entity_columns: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp_column: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    /// Feature view (or feature) names, as the source code names them.
    pub features: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_from: Option<ImportedFrom>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Unsupported {
    pub construct: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sql: Option<String>,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advice: Option<String>,
}

/// The JSON Schema of the format (generated from the types above).
pub fn json_schema() -> Value {
    let mut v = serde_json::to_value(schemars::schema_for!(Recovered)).expect("schema serialises");
    if let Value::Object(m) = &mut v {
        m.insert("$id".into(), Value::String("https://github.com/buchochelliq-labs/featlas/spec/fe-atlas-0.3.0/recovered-objects.schema.json".into()));
        m.insert(
            "title".into(),
            Value::String("FE Atlas recovered objects (featlas.recovered/v1)".into()),
        );
    }
    v
}

/// Read recovered objects: the format tag, the JSON Schema, then the types. Problems come back as
/// diagnostics with JSON-pointer paths.
pub fn parse(value: &Value) -> Result<Recovered, Vec<Diagnostic>> {
    let schema = json_schema();
    let validator = jsonschema::draft202012::new(&schema).map_err(|e| {
        vec![Diagnostic::new(
            "RECOVERED_SCHEMA_INTERNAL",
            Stage::Schema,
            "FEA-REV-001",
            "",
            e.to_string(),
        )]
    })?;
    let mut out: Vec<Diagnostic> = validator
        .iter_errors(value)
        .map(|e| {
            Diagnostic::new(
                "RECOVERED_INVALID",
                Stage::Schema,
                "FEA-REV-001",
                e.instance_path().to_string(),
                e.to_string(),
            )
        })
        .collect();
    if value.get("format").and_then(Value::as_str) != Some(FORMAT) {
        out.push(Diagnostic::new(
            "RECOVERED_FORMAT",
            Stage::Schema,
            "FEA-REV-001",
            "/format",
            format!("format must be {FORMAT}"),
        ));
    }
    if !out.is_empty() {
        return Err(out);
    }
    serde_json::from_value(value.clone()).map_err(|e| {
        vec![Diagnostic::new(
            "RECOVERED_INVALID",
            Stage::Schema,
            "FEA-REV-001",
            "",
            e.to_string(),
        )]
    })
}
