//! Lineage through a persisted join (FE Atlas spec 0.3.0): explicit column origins
//! (`origin: {source, column}`), tool-neutral `build` provenance and `persisted_join`.

use featlas_core::lineage::{feature_lineage, lineage_diagnostics};
use featlas_core::load::load_path;
use featlas_core::model::{Origin, Project, SourceColumnRef};
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn example() -> Project {
    let (loaded, report) =
        load_path(&root().join("examples/persisted_join/customer_orders.yaml")).unwrap();
    assert!(report.passed(), "{:#?}", report.diagnostics);
    loaded.unwrap().project
}

#[test]
fn persisted_join_example_validates_and_passes_its_fixtures() {
    use featlas_core::fixtures::{run_suites, CaseStatus};
    let p = example();
    let s = run_suites(&p, None, &Default::default(), false);
    assert!(s.cases.len() >= 10);
    assert!(
        s.cases.iter().all(|c| c.status == CaseStatus::Passed),
        "{:#?}",
        s.cases
    );
}

#[test]
fn feature_lineage_reaches_the_original_sources_through_the_feature_table() {
    let p = example();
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
    assert_eq!(co.persisted_join.as_ref().unwrap().base, "orders");
    let seg = co
        .columns
        .iter()
        .find(|c| c.column == "customer_segment")
        .unwrap();
    assert_eq!(
        (seg.source.as_deref(), seg.source_column.as_deref()),
        (Some("customers"), Some("segment"))
    );
    let b = co.build.as_ref().unwrap();
    assert_eq!(
        (b.tool.as_str(), b.reference.as_deref().unwrap_or_default()),
        ("dbt", "model.shop.customer_orders")
    );
    let orders = l.sources.iter().find(|s| s.source == "orders").unwrap();
    assert_eq!(
        orders.build.as_ref().unwrap().depends_on,
        vec!["source.shop.raw.orders".to_string()]
    );
    assert!(
        l.sources
            .iter()
            .find(|s| s.source == "customers")
            .unwrap()
            .build
            .is_none(),
        "a plain table has no build"
    );
    let raw = orders
        .columns
        .iter()
        .find(|c| c.column == "amount")
        .unwrap();
    assert_eq!(raw.origin, Origin::Text("shop_raw.orders.amount".into()));
    assert!(
        raw.source.is_none(),
        "text origins are external and not followed"
    );
}

#[test]
fn origins_naming_undeclared_sources_or_columns_are_warnings_with_paths() {
    let mut p = example();
    let co = p
        .sources
        .iter_mut()
        .find(|s| s.id == "customer_orders")
        .unwrap();
    co.lineage.upstream_columns[3].origin = Origin::Column(SourceColumnRef {
        source: "nowhere".into(),
        column: "amount".into(),
    });
    co.lineage.upstream_columns[4].origin = Origin::Column(SourceColumnRef {
        source: "customers".into(),
        column: "segmnt".into(),
    });
    let d = lineage_diagnostics(&p);
    let find = |code: &str| {
        d.iter()
            .find(|x| x.code == code)
            .unwrap_or_else(|| panic!("{code}: {d:#?}"))
    };
    assert!(find("LINEAGE_UNKNOWN_SOURCE")
        .path
        .ends_with("/lineage/upstream_columns/3/origin/source"));
    assert!(find("LINEAGE_UNKNOWN_UPSTREAM_COLUMN")
        .path
        .ends_with("/lineage/upstream_columns/4/origin/column"));
    assert!(
        d.iter().all(|x| !x.is_error()),
        "provenance checks are warnings for now"
    );
}

#[test]
fn build_dependencies_link_sources_and_cycles_are_reported() {
    let mut p = example();
    // orders now claims to be built from customer_orders, which is built from orders.
    let orders = p.sources.iter_mut().find(|s| s.id == "orders").unwrap();
    orders
        .build
        .as_mut()
        .unwrap()
        .depends_on
        .push("model.shop.customer_orders".into());
    let d = lineage_diagnostics(&p);
    assert!(
        d.iter().any(|x| x.code == "LINEAGE_CYCLE" && !x.is_error()),
        "{d:#?}"
    );
}

#[test]
fn two_sources_claiming_one_build_reference_is_a_warning() {
    let mut p = example();
    let r = p
        .sources
        .iter()
        .find(|s| s.id == "orders")
        .unwrap()
        .build
        .clone();
    p.sources
        .iter_mut()
        .find(|s| s.id == "customers")
        .unwrap()
        .build = r;
    let d = lineage_diagnostics(&p);
    assert!(
        d.iter()
            .any(|x| x.code == "BUILD_DUPLICATE_REFERENCE" && !x.is_error()),
        "{d:#?}"
    );
}

#[test]
fn the_core_and_its_schema_do_not_mention_any_build_tool() {
    let mut hits = Vec::new();
    for e in std::fs::read_dir(root().join("crates/featlas-core/src")).unwrap() {
        let p = e.unwrap().path();
        if std::fs::read_to_string(&p)
            .unwrap()
            .to_lowercase()
            .contains("dbt")
        {
            hits.push(p.display().to_string());
        }
    }
    // The 0.3.0 spec documents and schemas (published as the core spec).
    for e in std::fs::read_dir(root().join("spec/fe-atlas-0.3.0")).unwrap() {
        let p = e.unwrap().path();
        if std::fs::read_to_string(&p)
            .unwrap()
            .to_lowercase()
            .contains("dbt")
        {
            hits.push(p.display().to_string());
        }
    }
    assert!(hits.is_empty(), "{hits:?}");
}

#[test]
fn build_provenance_is_metadata_and_does_not_change_identities() {
    use featlas_core::canon::logical_identities;
    let p = example();
    let mut q = p.clone();
    let b = q.sources.iter_mut().find(|s| s.id == "customer_orders").unwrap().build.as_mut().unwrap();
    b.reference = Some("models/renamed".into());
    b.depends_on.push("models/other".into());
    let (a, b) = (logical_identities(&p), logical_identities(&q));
    assert_eq!(a.sources, b.sources);
    assert_eq!(a.features, b.features);
}
