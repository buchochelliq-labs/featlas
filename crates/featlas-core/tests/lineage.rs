//! Lineage through a persisted join (FE Atlas issue #8): a feature reads a feature table
//! (`customer_orders`) whose columns come from two declared sources (`orders`, built by dbt,
//! and `customers`, a plain table). Lineage must reach both original sources, column by column,
//! and carry the dbt model metadata.

use featlas_core::lineage::{feature_lineage, lineage_diagnostics};
use featlas_core::load::{load_path, load_project};
use featlas_core::parse::Format;
use std::path::PathBuf;

fn example() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/persisted_join/customer_orders.yaml")
}

#[test]
fn persisted_join_example_validates_and_passes_its_fixtures() {
    use featlas_core::fixtures::{run_suites, CaseStatus};
    let (loaded, report) = load_path(&example()).unwrap();
    assert!(report.passed(), "{:#?}", report.diagnostics);
    let s = run_suites(&loaded.unwrap().project, None, &Default::default(), false);
    assert!(s.cases.len() >= 10);
    assert!(
        s.cases.iter().all(|c| c.status == CaseStatus::Passed),
        "{:#?}",
        s.cases
    );
}

#[test]
fn feature_lineage_reaches_the_original_sources_through_the_feature_table() {
    let (loaded, _) = load_path(&example()).unwrap();
    let p = loaded.unwrap().project;
    let l = feature_lineage(&p, "customer.business_amount_7d").unwrap();
    let ids: Vec<&str> = l.sources.iter().map(|s| s.source.as_str()).collect();
    assert!(
        ids.contains(&"customer_orders") && ids.contains(&"orders") && ids.contains(&"customers"),
        "{ids:?}"
    );
    assert_eq!(
        l.original_sources,
        vec!["customers".to_string(), "orders".to_string()]
    );
    let co = l
        .sources
        .iter()
        .find(|s| s.source == "customer_orders")
        .unwrap();
    assert_eq!(
        co.upstream_sources,
        vec!["customers".to_string(), "orders".to_string()]
    );
    let seg = co
        .columns
        .iter()
        .find(|c| c.column == "customer_segment")
        .unwrap();
    assert_eq!(seg.source.as_deref(), Some("customers"));
    assert_eq!(seg.source_column.as_deref(), Some("segment"));
    assert_eq!(co.dbt.as_ref().unwrap()["model"], "customer_orders");
    let orders = l.sources.iter().find(|s| s.source == "orders").unwrap();
    assert_eq!(
        orders.dbt.as_ref().unwrap()["unique_id"],
        "model.shop.stg_orders"
    );
    let customers = l.sources.iter().find(|s| s.source == "customers").unwrap();
    assert!(
        customers.dbt.is_none(),
        "customers is a plain table that no dbt project builds"
    );
    // External origins (not a declared source) stay as text.
    let raw = orders
        .columns
        .iter()
        .find(|c| c.column == "amount")
        .unwrap();
    assert_eq!(raw.origin, "shop_raw.orders.amount");
    assert!(raw.source.is_none());
}

#[test]
fn bad_lineage_references_and_dbt_metadata_are_reported_with_paths() {
    let text = std::fs::read_to_string(example()).unwrap();
    let broken = text
        .replace("origin: customers.segment", "origin: customers.segmnt")
        .replacen("model: stg_orders", "model: ''", 1);
    let (_, report) = load_project(broken.as_bytes(), Format::Yaml);
    let codes: Vec<(&str, &str)> = report
        .diagnostics
        .iter()
        .map(|d| (d.code.as_str(), d.path.as_str()))
        .collect();
    assert!(
        codes
            .iter()
            .any(|(c, p)| *c == "LINEAGE_UNKNOWN_UPSTREAM_COLUMN"
                && p.contains("/lineage/upstream_columns/")),
        "{codes:?}"
    );
    assert!(
        codes
            .iter()
            .any(|(c, p)| *c == "DBT_EXTENSION_INVALID"
                && p.ends_with("/extensions/dev.featlas:dbt")),
        "{codes:?}"
    );
    assert!(report
        .diagnostics
        .iter()
        .filter(|d| d.code.starts_with("LINEAGE_") || d.code.starts_with("DBT_"))
        .all(|d| d.location.is_some()));
}

#[test]
fn a_source_derived_from_itself_is_a_cycle() {
    let (loaded, _) = load_path(&example()).unwrap();
    let mut p = loaded.unwrap().project;
    let orders = p.sources.iter_mut().find(|s| s.id == "orders").unwrap();
    orders.lineage.upstream_columns[0].origin = "customer_orders.order_id".into();
    let d = lineage_diagnostics(&p);
    assert!(d.iter().any(|d| d.code == "LINEAGE_CYCLE"), "{d:#?}");
}
