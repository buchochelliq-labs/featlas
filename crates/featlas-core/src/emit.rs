//! Writing a typed [`Project`] back to a document (YAML or JSON).
//!
//! Tools that keep their own model (for example a visual editor) convert it to a [`Project`],
//! write it with [`to_yaml`] or [`to_json`], and validate it with [`check_model`]. The output
//! always re-reads under the restricted profile of [`crate::parse`]: strings YAML could misread
//! (`yes`, `1.0`, `2026-01-01`, `a: b`, ...) are double-quoted, key order follows the model, and
//! the same model always gives the same text. Comments and the original layout of a hand-written
//! document are not kept; the model, its logical identities and every value are.

use crate::diag::SourceLocation;
use crate::load::{load_project, LoadReport};
use crate::model::Project;
use crate::parse::{resolve_plain, Format};
use serde_json::{Map, Value};

/// The project as pretty-printed JSON (two-space indent, trailing newline).
pub fn to_json(project: &Project) -> String {
    let mut s = serde_json::to_string_pretty(&to_value(project)).expect("model serialises");
    s.push('\n');
    s
}

/// The project as YAML in the restricted profile (block style, two-space indent).
pub fn to_yaml(project: &Project) -> String {
    value_to_yaml(&to_value(project))
}

/// The project as the JSON value a document would parse to.
pub fn to_value(project: &Project) -> Value {
    let mut v = serde_json::to_value(project).expect("model serialises");
    // Objects that name a profile omit the fields their profile supplies (spec 0.3.0).
    crate::profiles::compact(&mut v);
    v
}

/// Write the project as YAML and run the full staged validation (parse, schema, references and
/// types) on that text. Diagnostic `path`s are JSON pointers into the model (for example
/// `/features/0/entity`), so an editor can map them back to its own objects; `location`s are
/// lines and columns in the text [`to_yaml`] returns.
pub fn check_model(project: &Project) -> LoadReport {
    load_project(to_yaml(project).as_bytes(), Format::Yaml).1
}

/// Any JSON value as restricted-profile YAML.
pub fn value_to_yaml(v: &Value) -> String {
    let mut out = String::new();
    match v {
        Value::Object(m) if !m.is_empty() => write_map(&mut out, m, 0, false),
        Value::Array(a) if !a.is_empty() => write_seq(&mut out, a, 0),
        other => {
            out.push_str(&scalar(other));
            out.push('\n');
        }
    }
    out
}

fn is_block(v: &Value) -> bool {
    match v {
        Value::Object(m) => !m.is_empty(),
        Value::Array(a) => !a.is_empty(),
        _ => false,
    }
}

fn pad(out: &mut String, n: usize) {
    out.extend(std::iter::repeat_n(' ', n));
}

fn write_map(out: &mut String, m: &Map<String, Value>, indent: usize, inline_first: bool) {
    for (i, (k, v)) in m.iter().enumerate() {
        if i > 0 || !inline_first {
            pad(out, indent);
        }
        out.push_str(&string(k));
        out.push(':');
        write_child(out, v, indent);
    }
}

fn write_seq(out: &mut String, a: &[Value], indent: usize) {
    for v in a {
        pad(out, indent);
        out.push('-');
        match v {
            Value::Object(m) if !m.is_empty() => {
                out.push(' ');
                write_map(out, m, indent + 2, true);
            }
            Value::Array(inner) if !inner.is_empty() => {
                out.push('\n');
                write_seq(out, inner, indent + 2);
            }
            other => {
                out.push(' ');
                out.push_str(&scalar(other));
                out.push('\n');
            }
        }
    }
}

/// After `key:` — either ` scalar\n` or a nested block on the following lines.
fn write_child(out: &mut String, v: &Value, indent: usize) {
    if is_block(v) {
        out.push('\n');
        match v {
            Value::Object(m) => write_map(out, m, indent + 2, false),
            Value::Array(a) => write_seq(out, a, indent + 2),
            _ => unreachable!(),
        }
    } else {
        out.push(' ');
        out.push_str(&scalar(v));
        out.push('\n');
    }
}

fn scalar(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => string(s),
        Value::Object(_) => "{}".into(),
        Value::Array(_) => "[]".into(),
    }
}

/// A string plain when it is unambiguously a string in every YAML reader, otherwise as a
/// double-quoted JSON string (JSON escapes are valid YAML double-quoted escapes).
fn string(s: &str) -> String {
    if plain_ok(s) {
        s.to_string()
    } else {
        serde_json::to_string(s).expect("string serialises")
    }
}

fn plain_ok(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    if !s.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '_' | '.' | '/' | '-' | '@' | ' ' | ',' | '(' | ')')
    }) {
        return false;
    }
    if s.ends_with(' ') || s.contains("  ") {
        return false;
    }
    let at = SourceLocation { line: 1, column: 1 };
    matches!(resolve_plain(s, "", &at), Ok(Value::String(ref r)) if r == s)
}
