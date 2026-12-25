"""Reverse engineering end to end on local Spark (featlas_reverse).

Legacy SQL (examples/reverse/customer_wide_features.sql) runs unchanged over synthetic sources and
produces the legacy wide table. From it and the table descriptions the drafter writes a spec whose
characterization cases use the legacy outputs as goldens; the core must reproduce them. The spec is
split by domain, every split table is regenerated through the generated Spark SQL, and the
regenerated values must equal the legacy table column by column. A late-arriving row then shows
the one intended divergence: the legacy code is not point-in-time correct, the spec is.
"""

from __future__ import annotations

import json
from datetime import datetime
from pathlib import Path

import pytest

pytest.importorskip("pyspark")
pytest.importorskip("sqlglot")
yaml = pytest.importorskip("yaml")

from spark_session import LIVE, get_spark  # noqa: E402

import featlas  # noqa: E402
from featlas_databricks.differential import register_source  # noqa: E402
from featlas_databricks.runner import SnapshotRun  # noqa: E402
from featlas_reverse import describe  # noqa: E402
from featlas_reverse.analyze import analyze_sql  # noqa: E402
from featlas_reverse.characterize import legacy_sample  # noqa: E402
from featlas_reverse.draft import draft_spec, to_yaml  # noqa: E402
from featlas_reverse.split import analyze_split, apply_split  # noqa: E402

pytestmark = pytest.mark.skipif(LIVE, reason="local Spark only")

ROOT = Path(__file__).resolve().parents[2]
EX = ROOT / "examples/reverse"
AS_OF = "2026-06-01T00:00:00Z"


def _order(i, tenant, cust, at, status="settled", amount=1000, discount=0, channel="web", pay="card", ship=2, test=False, ingested=None):
    return {"order_id": f"o{i}", "tenant_id": tenant, "customer_id": cust, "ordered_at": at, "ingested_at": ingested or at, "status": status, "amount_cents": amount, "discount_cents": discount, "channel": channel, "payment_method": pay, "shipping_days": ship, "is_test": test}


CUSTOMERS = [
    {"tenant_id": t, "customer_id": c, "registered_at": "2026-01-15T00:00:00Z", "ingested_at": "2026-01-15T00:00:00Z"}
    for t, c in (("tenant_a", "c1"), ("tenant_a", "c2"), ("tenant_b", "c1"))
]
ORDERS = [
    _order(1, "tenant_a", "c1", "2026-05-02T00:00:00Z", amount=1200, channel="web", pay="card", ship=3),
    _order(2, "tenant_a", "c1", "2026-05-10T00:00:00Z", status="returned", amount=800, channel="store", pay="wallet", ship=1),
    _order(3, "tenant_a", "c1", "2026-05-31T23:59:59Z", status="pending", amount=500, discount=50, channel="web", pay="invoice", ship=5),
    _order(4, "tenant_a", "c1", "2026-05-20T00:00:00Z", amount=99999, test=True),  # excluded: test order
    _order(5, "tenant_a", "c1", "2026-05-01T23:59:59Z", amount=7),  # excluded: before the 30-day window
    _order(6, "tenant_a", "c1", "2026-06-01T00:00:00Z", amount=7),  # excluded: exclusive upper bound
    _order(7, "tenant_a", "c2", "2026-05-15T00:00:00Z", status="settled", amount=300, discount=30, channel="store", pay="card", ship=2),
    _order(8, "tenant_b", "c1", "2026-05-16T00:00:00Z", status="cancelled", amount=450, channel="web", pay="wallet", ship=4),
    _order(9, "tenant_b", "c1", "2026-05-17T00:00:00Z", status="settled", amount=650, discount=65, channel="web", pay="card", ship=6),
]


@pytest.fixture(scope="module")
def spark():
    return get_spark()


@pytest.fixture(scope="module")
def inputs():
    sql = (EX / "customer_wide_features.sql").read_text(encoding="utf-8")
    descs = {n: describe.load(EX / f"{n}.table.json") for n in ("orders", "customers", "customer_wide")}
    return sql, analyze_sql(sql), descs


def _register(spark, descs, orders, customers):
    def spec(d):
        return {"columns": [{"physical": c["name"], "logical": c["name"], "type": {"integer": "BIGINT", "number": "DOUBLE", "string": "STRING", "boolean": "BOOLEAN", "timestamp": "TIMESTAMP", "date": "DATE"}[describe.logical_type(c["type"])]} for c in d["columns"]]}

    register_source(spark, "legacy_orders", spec(descs["orders"]), orders)
    register_source(spark, "legacy_customers", spec(descs["customers"]), customers)
    return {"main.sales.orders": "legacy_orders", "main.crm.customers": "legacy_customers"}


def _draft(spark, inputs, orders):
    sql, analysis, descs = inputs
    views = _register(spark, descs, orders, CUSTOMERS)
    legacy = legacy_sample(spark, analysis, views, AS_OF)
    sample = {"as_of": AS_OF, "coverage_end": "2026-06-02T00:00:00Z", "legacy_rows": legacy, "source_rows": {"customers": CUSTOMERS, "orders": orders}}
    out = draft_spec(descs["customer_wide"], analysis, {d["table"]: d for d in (descs["orders"], descs["customers"])}, {"samples": [sample]})
    return out, legacy


def test_draft_reproduces_legacy_outputs(spark, inputs):
    out, legacy = _draft(spark, inputs, ORDERS)
    rep = out["report"]
    assert not [q for q in rep["questions"] if q["blocking"]], rep["questions"]
    assert {a["decision"] for a in rep["assumptions"]} >= {"population.table", "sources.main.sales.orders.available_time"}
    doc = to_yaml(out["project"])
    p = featlas.Project(doc)
    res = p.run_fixtures()
    assert res["summary"]["failed"] == 0, [c for c in res["summary"]["cases"] if c["status"] == "failed"]
    characterized = [c for c in res["summary"]["cases"] if "characterization" in c["case"]]
    aggregates = [o.name for o in inputs[1].outputs if o.kind == "aggregate"]
    assert {c["case"].split("_characterization")[0] for c in characterized} >= set(aggregates), "every aggregate has a legacy-golden case"
    omitted = {a["decision"].split(".")[-1] for a in rep["assumptions"] if a["value"] == "omitted"}
    derived = {o.name for o in inputs[1].outputs if o.kind == "expression"}
    assert len(characterized) + len(omitted) == len(aggregates) + len(derived), "each derived case is asserted or reported as omitted"
    assert len(legacy) == 3


def test_split_by_domain_regenerates_legacy_values(spark, inputs, tmp_path):
    out, legacy = _draft(spark, inputs, ORDERS)
    _, _, descs = inputs
    project = out["project"]
    analysis = analyze_split(project, "customer_wide", descs["customer_wide"])
    best = analysis["strategies"][0]
    assert best["strategy"] == "tag:domain" and best["metrics"]["groups"] == 6
    split = apply_split(project, "customer_wide", best["assignment"])
    doc = to_yaml(split["project"])
    p = featlas.Project(doc)
    assert p.run_fixtures()["summary"]["failed"] == 0
    dep = split["project"]["deployments"][0]["id"]
    gen = p.generate(dep)
    fixtures = {}
    for sid, rows in (("customers", CUSTOMERS), ("orders", ORDERS)):
        fixtures[sid] = rows
    regenerated: dict = {}
    snapshots: dict = {}
    for fs_id, art in gen["artifacts"].items():
        rel = {}
        for source, spec in art["expected_source_schemas"].items():
            register_source(spark, f"fx_{source}", spec, fixtures[source])
            rel[source] = f"fx_{source}"
        statuses = [{"source": s, "state": "available", "coverage_start": "2026-01-01T00:00:00Z", "coverage_end": "2026-06-02T00:00:00Z"} for s in ("customers", "orders")]
        cov = p.coverage(dep, fs_id, AS_OF, statuses)
        run = SnapshotRun(spark, art, AS_OF, cov, set(), rel, population_source="customers")
        snap = run.run_to_snapshot({"publication_id": "p", "publication_sequence": 1, "materialization_id": "m"})
        snapshots[art["output_table"]] = art["snapshot"]["view"]
        for row in snap:
            key = (row["tenant_id"], row["customer_id"])
            for m in split["mapping"].values():
                if m["group"] == fs_id.split("customer_wide_", 1)[1] and m["column"] in row:
                    regenerated.setdefault(key, {})[m["column"]] = row[m["column"]]
    for lrow in legacy:
        key = (lrow["tenant_id"], lrow["customer_id"])
        for col in split["mapping"]:
            got, want = regenerated[key][col], lrow[col]
            if isinstance(want, float) or isinstance(got, float):
                assert want is not None and got is not None and abs(got - want) <= 1e-9 * max(1, abs(want)), (key, col, got, want)
            else:
                assert got == want, (key, col, got, want)
    assert "CREATE OR REPLACE VIEW `main`.`features`.`customer_wide_featlas_compat`" in split["compatibility_view_sql"]
    # The generated parity SQL itself, run over the legacy rows and the regenerated snapshots.
    from featlas_reverse.parity import mapping_from_project, parity_sql

    spark.createDataFrame([{k: (datetime.fromisoformat(v.replace("Z", "+00:00")).replace(tzinfo=None) if k == "feature_ts" else v) for k, v in r.items() if not k.startswith("fl_state_")} for r in legacy]).createOrReplaceTempView("legacy_wide")
    sql = parity_sql("main.features.customer_wide", "feature_ts", ["tenant_id", "customer_id"], mapping_from_project(split["project"]), AS_OF)
    sql = sql.replace("`main`.`features`.`customer_wide`", "legacy_wide")
    for table, view in snapshots.items():
        sql = sql.replace(table, view)
    result = spark.sql(sql).collect()[0].asDict()
    assert result["rows_compared"] == 3 and result["missing_in_new"] == 0 and result["missing_in_legacy"] == 0, result
    assert all(v == 0 for k, v in result.items() if k.startswith("mismatched_")), result


def test_late_arrival_is_a_reported_legacy_divergence(spark, inputs):
    """An order that arrived after as_of: the legacy SQL counts it, the spec must not."""
    late = _order(10, "tenant_b", "c1", "2026-05-20T00:00:00Z", amount=111, channel="store", pay="card", ingested="2026-06-03T00:00:00Z")
    out, legacy = _draft(spark, inputs, ORDERS + [late])
    p = featlas.Project(to_yaml(out["project"]))
    failed = [c for c in p.run_fixtures()["summary"]["cases"] if c["status"] == "failed"]
    assert failed, "the point-in-time leak must surface as characterization failures"
    assert {c["case"].split("_characterization")[0] for c in failed} >= {"orders_30d", "store_orders_30d"}
    for c in failed:
        assert "tenant_b" in json.dumps(c), "only the entity with the late row diverges"


def test_conditional_sum_with_else_zero_keeps_zero_for_entities_without_matches():
    """SUM(CASE WHEN c THEN x ELSE 0 END): an entity whose rows all fail c is 0, not null."""
    a = analyze_sql("SELECT o.tenant_id, o.customer_id, SUM(CASE WHEN o.status = 'settled' THEN o.amount_cents ELSE 0 END) AS settled "
                    "FROM main.sales.orders o WHERE o.ordered_at >= :as_of - INTERVAL 30 DAYS AND o.ordered_at < :as_of GROUP BY o.tenant_id, o.customer_id")
    [o] = [x for x in a.outputs if x.kind == "aggregate"]
    assert o.operation == "sum" and o.filter is not None and o.coalesce_zero


def test_parity_sql_flags_one_sided_nulls_and_rows_missing_from_one_split_table(spark):
    """Tolerance comparisons must count NULL-vs-value as a mismatch, and an entity absent from
    one split table must be counted even when the union of keys still contains it."""
    from featlas_reverse.parity import parity_sql

    spark.createDataFrame([("t", "a", 1.0, 5), ("t", "b", 2.0, 6)], "tenant_id string, customer_id string, x double, y bigint").createOrReplaceTempView("p_legacy")
    spark.createDataFrame([("t", "a", None), ("t", "b", 2.0)], "tenant_id string, customer_id string, x double").selectExpr("*", "TIMESTAMP '2026-06-01 00:00:00' AS feature_as_of").createOrReplaceTempView("p_new_x")
    spark.createDataFrame([("t", "a", 5)], "tenant_id string, customer_id string, y bigint").selectExpr("*", "TIMESTAMP '2026-06-01 00:00:00' AS feature_as_of").createOrReplaceTempView("p_new_y")
    spark.sql("SELECT *, TIMESTAMP '2026-06-01 00:00:00' AS feature_ts FROM p_legacy").createOrReplaceTempView("p_legacy_ts")
    mapping = {"x": {"table": "main.f.p_new_x", "column": "x"}, "y": {"table": "main.f.p_new_y", "column": "y"}}
    sql = parity_sql("main.f.legacy", "feature_ts", ["tenant_id", "customer_id"], mapping, "2026-06-01T00:00:00Z", tolerances={"x": {"absolute": 0, "relative": 1e-9}})
    for fq, view in (("`main`.`f`.`legacy`", "p_legacy_ts"), ("`main`.`f`.`p_new_x`", "p_new_x"), ("`main`.`f`.`p_new_y`", "p_new_y")):
        sql = sql.replace(fq, view)
    r = spark.sql(sql).collect()[0].asDict()
    assert r["mismatched_x"] == 1, "legacy 1.0 vs regenerated NULL is a mismatch"
    assert r["missing_in_p_new_y"] == 1 and r["missing_in_p_new_x"] == 0
    assert r["missing_in_new"] == 0, "the union alone would have hidden the missing row"


RICH_SQL = """
WITH real_orders AS (
  SELECT order_id, tenant_id, customer_id, ordered_at, ingested_at, status, channel, amount_cents AS amount
  FROM main.sales.orders WHERE is_test = false
),
kept AS (SELECT * FROM real_orders r WHERE r.status <> 'cancelled')
SELECT
  k.tenant_id,
  k.customer_id,
  :as_of AS feature_ts,
  COUNT(*) AS orders_30d,
  COUNT(*) FILTER (WHERE k.ordered_at >= :as_of - INTERVAL 7 DAYS) AS orders_7d,
  SUM(CASE WHEN k.ordered_at >= :as_of - INTERVAL 14 DAYS THEN k.amount END) AS spend_14d,
  TIMESTAMPDIFF(SECOND, MAX(k.ordered_at), :as_of) AS seconds_since_last_order,
  TIMESTAMPDIFF(SECOND, MAX(k.ordered_at) FILTER (WHERE k.channel = 'web'), :as_of) AS seconds_since_last_web_order,
  MAX_BY(k.status, k.ordered_at) AS last_status,
  MIN_BY(k.amount, k.ordered_at) AS first_amount_30d,
  orders_7d / NULLIF(orders_30d, 0) AS share_7d
FROM kept k
WHERE k.ordered_at >= :as_of - INTERVAL 30 DAYS AND k.ordered_at < :as_of
GROUP BY k.tenant_id, k.customer_id
"""


def test_analyzer_inlines_ctes_and_reads_windows_recency_and_lookups():
    a = analyze_sql(RICH_SQL)
    assert a.tables == {"k": "main.sales.orders"} and not a.unsupported, a.unsupported
    by = {o.name: o for o in a.outputs}
    assert by["orders_7d"].window.lookback_seconds == 7 * 86400 and by["orders_7d"].filter is None
    assert by["spend_14d"].window.lookback_seconds == 14 * 86400 and by["spend_14d"].value == {"kind": "column", "input": "k", "column": "amount_cents"}
    assert by["orders_30d"].window is None and a.window.lookback_seconds == 30 * 86400
    assert by["seconds_since_last_order"].kind == "recency" and by["seconds_since_last_order"].event_column == "ordered_at"
    assert by["seconds_since_last_web_order"].filter["operator"] == "equal"
    assert by["last_status"].kind == "lookup" and by["last_status"].order_by == [{"input": "k", "column": "ordered_at", "direction": "desc"}]
    assert by["first_amount_30d"].order_by[0]["direction"] == "asc"
    # CTE filters become shared filters on the base table.
    assert {f["args"][0]["column"] for f in a.filters} == {"is_test", "status"}


@pytest.mark.parametrize("expr, reason", [
    ("DATEDIFF(:as_of, MAX(o.ordered_at))", "calendar-day"),
    ("TIMESTAMPDIFF(MINUTE, MAX(o.ordered_at), :as_of)", "whole seconds"),
    ("COUNT(*) FILTER (WHERE o.ordered_at < :as_of - INTERVAL 7 DAYS)", "windows end at as_of"),
    ("MAX_BY(o.status, o.ordered_at + INTERVAL 1 SECOND)", "order by a column"),
])
def test_analyzer_reports_constructs_without_an_exact_spec_form(expr, reason):
    a = analyze_sql(f"SELECT o.customer_id, {expr} AS x FROM main.sales.orders o "
                    "WHERE o.ordered_at >= :as_of - INTERVAL 30 DAYS AND o.ordered_at < :as_of GROUP BY o.customer_id")
    [u] = [u for u in a.unsupported if u.get("name") == "x"]
    assert reason in u["reason"], u


def test_analyzer_keeps_non_simple_ctes_as_unsupported():
    a = analyze_sql("WITH d AS (SELECT customer_id, COUNT(*) AS n FROM main.sales.orders GROUP BY customer_id) "
                    "SELECT o.customer_id, COUNT(*) AS c FROM main.sales.orders o WHERE o.ordered_at >= :as_of - INTERVAL 1 DAY AND o.ordered_at < :as_of GROUP BY o.customer_id")
    assert [u["name"] for u in a.unsupported if u["construct"] == "CTE"] == ["d"]


def test_draft_with_windows_recency_and_lookups_reproduces_legacy_outputs(spark, inputs):
    _, _, descs = inputs
    analysis = analyze_sql(RICH_SQL)
    views = _register(spark, descs, ORDERS, CUSTOMERS)
    legacy = legacy_sample(spark, analysis, views, AS_OF)
    by_key = {(r["tenant_id"], r["customer_id"]): r for r in legacy}
    a_c1 = by_key[("tenant_a", "c1")]
    assert a_c1["seconds_since_last_order"] == 1 and a_c1["last_status"] == "pending" and a_c1["first_amount_30d"] == 1200
    assert a_c1["orders_7d"] == 1 and a_c1["spend_14d"] == 500
    assert by_key[("tenant_a", "c2")]["fl_state_seconds_since_last_web_order"] == "empty"
    target = {"table": "main.features.customer_rich", "columns": [{"name": n, "type": t} for n, t in (
        ("tenant_id", "string"), ("customer_id", "string"), ("feature_ts", "timestamp"), ("orders_30d", "bigint"), ("orders_7d", "bigint"),
        ("spend_14d", "bigint"), ("seconds_since_last_order", "bigint"), ("seconds_since_last_web_order", "bigint"),
        ("last_status", "string"), ("first_amount_30d", "bigint"), ("share_7d", "double"))]}
    sample = {"as_of": AS_OF, "coverage_end": "2026-06-02T00:00:00Z", "legacy_rows": legacy, "source_rows": {"customers": CUSTOMERS, "orders": ORDERS}}
    out = draft_spec(target, analysis, {d["table"]: d for d in (descs["orders"], descs["customers"])}, {"samples": [sample]})
    assert out["project"] is not None, out["report"]
    feats = {f["id"].split(".", 1)[1]: f for f in out["project"]["features"]}
    assert feats["orders_7d"]["time"]["window"]["lookback_seconds"] == 7 * 86400
    assert feats["share_7d"]["time"]["window"]["lookback_seconds"] == 30 * 86400
    assert feats["seconds_since_last_order"]["transform"]["kind"] == "recency"
    assert feats["last_status"]["transform"] == {**feats["last_status"]["transform"], "kind": "lookup", "on_tie": "error"}
    assert any("MAX_BY" in a["why"] for a in out["report"]["assumptions"])
    v = featlas.validate(to_yaml(out["project"]))
    assert v["passed"], [(d["path"], d["message"]) for d in v["report"]["diagnostics"] if d["severity"] == "error"]
    p = featlas.Project(to_yaml(out["project"]))
    res = p.run_fixtures()["summary"]
    assert res["failed"] == 0, [c for c in res["cases"] if c["status"] == "failed"]
    characterized = {c["case"].split("_characterization")[0] for c in res["cases"] if "characterization" in c["case"] and c["status"] == "passed"}
    assert characterized >= {"orders_7d", "spend_14d", "seconds_since_last_order", "seconds_since_last_web_order", "last_status", "first_amount_30d"}
    # Regenerate on Spark from the drafted spec (Databricks lowering) and compare with the legacy table.
    dep = out["project"]["deployments"][0]["id"]
    gen = p.generate(dep)
    [art] = gen["artifacts"].values()
    rel = {}
    for source, spec in art["expected_source_schemas"].items():
        register_source(spark, f"rx_{source}", spec, {"customers": CUSTOMERS, "orders": ORDERS}[source])
        rel[source] = f"rx_{source}"
    statuses = [{"source": s, "state": "available", "coverage_start": "2026-01-01T00:00:00Z", "coverage_end": "2026-06-02T00:00:00Z"} for s in ("customers", "orders")]
    run = SnapshotRun(spark, art, AS_OF, p.coverage(dep, "customer_rich", AS_OF, statuses), set(), rel, population_source="customers")
    snap = {(r["tenant_id"], r["customer_id"]): r for r in run.run_to_snapshot({"publication_id": "p", "publication_sequence": 1, "materialization_id": "m"})}
    for key, lrow in by_key.items():
        for col in feats:
            got, want = snap[key][col], lrow[col]
            if isinstance(want, float) or isinstance(got, float):
                assert want is not None and got is not None and abs(got - want) <= 1e-9 * max(1, abs(want)), (key, col, got, want)
            else:
                assert got == want, (key, col, got, want)


JOIN_SQL = """
SELECT o.tenant_id, o.customer_id, :as_of AS feature_ts,
  COUNT(*) AS orders_30d,
  COUNT(*) FILTER (WHERE ch.channel_group = 'online') AS online_orders_30d,
  SUM(o.amount_cents * p.multiplier) AS weighted_spend_30d,
  MAX_BY(ch.channel_group, o.ordered_at) AS last_channel_group
FROM main.sales.orders o
LEFT JOIN main.sales.channels ch ON ch.channel = o.channel
JOIN main.sales.tenant_policy p ON p.tenant_id = o.tenant_id
  AND o.ordered_at >= p.valid_from AND (p.valid_to IS NULL OR o.ordered_at < p.valid_to)
WHERE o.ordered_at >= :as_of - INTERVAL 30 DAYS AND o.ordered_at < :as_of AND o.is_test = false
GROUP BY o.tenant_id, o.customer_id
"""
CHANNELS_DESC = {"table": "main.sales.channels", "primary_key": ["channel"], "columns": [
    {"name": "channel", "type": "string", "nullable": False}, {"name": "channel_group", "type": "string"},
    {"name": "updated_at", "type": "timestamp", "nullable": False}, {"name": "ingested_at", "type": "timestamp", "nullable": False}]}
POLICY_DESC = {"table": "main.sales.tenant_policy", "primary_key": ["tenant_id", "valid_from"], "columns": [
    {"name": "tenant_id", "type": "string", "nullable": False}, {"name": "valid_from", "type": "timestamp", "nullable": False},
    {"name": "valid_to", "type": "timestamp"}, {"name": "multiplier", "type": "double"}, {"name": "ingested_at", "type": "timestamp", "nullable": False}]}
CHANNELS = [  # 'invoice' is not a channel: the LEFT JOIN keeps those orders with a null group
    {"channel": "web", "channel_group": "online", "updated_at": "2026-01-01T00:00:00Z", "ingested_at": "2026-01-01T00:00:00Z"},
    {"channel": "store", "channel_group": "offline", "updated_at": "2026-01-01T00:00:00Z", "ingested_at": "2026-01-01T00:00:00Z"},
]
POLICY = [  # tenant_a's multiplier changes on 2026-05-15; tenant_b has one open interval
    {"tenant_id": "tenant_a", "valid_from": "2026-01-01T00:00:00Z", "valid_to": "2026-05-15T00:00:00Z", "multiplier": 1.0, "ingested_at": "2026-01-01T00:00:00Z"},
    {"tenant_id": "tenant_a", "valid_from": "2026-05-15T00:00:00Z", "valid_to": None, "multiplier": 2.0, "ingested_at": "2026-05-01T00:00:00Z"},
    {"tenant_id": "tenant_b", "valid_from": "2026-01-01T00:00:00Z", "valid_to": None, "multiplier": 0.5, "ingested_at": "2026-01-01T00:00:00Z"},
]


def test_analyzer_reads_equi_and_valid_time_joins():
    a = analyze_sql(JOIN_SQL)
    ch, p = a.joins
    assert ch["kind"] == "left" and ch["on"] == [[("o", "channel"), ("ch", "channel")]] and ch["valid_time"] is None
    assert p["kind"] == "inner" and p["valid_time"] == {"probe": ("o", "ordered_at"), "valid_from": "valid_from", "valid_to": "valid_to"}
    assert not a.unsupported


def test_draft_with_joins_becomes_relationships_and_reproduces_legacy(spark, inputs):
    _, _, descs = inputs
    analysis = analyze_sql(JOIN_SQL)
    views = _register(spark, descs, ORDERS, CUSTOMERS)
    for name, desc, rows in (("legacy_channels", CHANNELS_DESC, CHANNELS), ("legacy_policy", POLICY_DESC, POLICY)):
        register_source(spark, name, {"columns": [{"physical": c["name"], "logical": c["name"], "type": {"string": "STRING", "timestamp": "TIMESTAMP", "double": "DOUBLE"}[c["type"]]} for c in desc["columns"]]}, rows)
    views.update({"main.sales.channels": "legacy_channels", "main.sales.tenant_policy": "legacy_policy"})
    legacy = legacy_sample(spark, analysis, views, AS_OF)
    by_key = {(r["tenant_id"], r["customer_id"]): r for r in legacy}
    # o1 (05-02, x1.0) 1200 + o2 (05-10, x1.0) 800 + o3 (05-31, x2.0) 500 = 3000
    assert by_key[("tenant_a", "c1")]["weighted_spend_30d"] == 3000.0 and by_key[("tenant_a", "c1")]["online_orders_30d"] == 2
    target = {"table": "main.features.customer_joined", "columns": [{"name": n, "type": t} for n, t in (
        ("tenant_id", "string"), ("customer_id", "string"), ("feature_ts", "timestamp"), ("orders_30d", "bigint"),
        ("online_orders_30d", "bigint"), ("weighted_spend_30d", "double"), ("last_channel_group", "string"))]}
    sample = {"as_of": AS_OF, "coverage_end": "2026-06-02T00:00:00Z", "legacy_rows": legacy,
              "source_rows": {"customers": CUSTOMERS, "orders": ORDERS, "channels": CHANNELS, "tenant_policy": POLICY}}
    sources = {d["table"]: d for d in (descs["orders"], descs["customers"], CHANNELS_DESC, POLICY_DESC)}
    # Default: tenant-scoped entity; the global channels table cannot be joined (SEM-ENT-002).
    scoped = draft_spec(target, analysis, sources, {"samples": [sample]})
    assert any("SEM-ENT-002" in u.get("reason", "") for u in scoped["report"]["unsupported"])
    assert {"online_orders_30d", "last_channel_group"} <= {k for k, m in scoped["report"]["mapping"].items() if "unsupported" in m}
    out = draft_spec(target, analysis, sources, {"samples": [sample], "entity": {"tenant_key": None}})
    assert out["project"] is not None, out["report"]
    rels = {x["id"]: x for x in out["project"]["relationships"]}
    assert rels["orders_to_channels"]["join_type"] == "left" and rels["orders_to_channels"]["temporal"] == {"mode": "none"}
    assert rels["orders_to_tenant_policy"]["join_type"] == "inner" and rels["orders_to_tenant_policy"]["temporal"]["mode"] == "as_of"
    feats = {f["id"].split(".", 1)[1]: f for f in out["project"]["features"]}
    # The inner join filters every feature's rows; the left join only touches the features that read it.
    assert [j["relationship"] for j in feats["orders_30d"]["transform"]["joins"]] == ["orders_to_tenant_policy"]
    assert {j["relationship"] for j in feats["online_orders_30d"]["transform"]["joins"]} == {"orders_to_channels", "orders_to_tenant_policy"}
    doc = to_yaml(out["project"])
    v = featlas.validate(doc)
    assert v["passed"], [(d["path"], d["message"]) for d in v["report"]["diagnostics"] if d["severity"] == "error"]
    p = featlas.Project(doc)
    res = p.run_fixtures()["summary"]
    assert res["failed"] == 0, [c for c in res["cases"] if c["status"] == "failed"]
    characterized = {c["case"].split("_characterization")[0] for c in res["cases"] if "characterization" in c["case"] and c["status"] == "passed"}
    assert characterized >= {"orders_30d", "online_orders_30d", "weighted_spend_30d", "last_channel_group"}, [(c["case"], c["status"], c.get("reason")) for c in res["cases"]]
    # Regenerate through the Databricks lowering on local Spark: column-by-column equal to legacy.
    dep = out["project"]["deployments"][0]["id"]
    [art] = p.generate(dep)["artifacts"].values()
    rows = {"customers": CUSTOMERS, "orders": ORDERS, "channels": CHANNELS, "tenant_policy": POLICY}
    rel = {}
    for source, spec in art["expected_source_schemas"].items():
        register_source(spark, f"jx_{source}", spec, rows[source])
        rel[source] = f"jx_{source}"
    statuses = [{"source": s, "state": "available", "coverage_start": "2026-01-01T00:00:00Z", "coverage_end": "2026-06-02T00:00:00Z"} for s in rows]
    run = SnapshotRun(spark, art, AS_OF, p.coverage(dep, "customer_joined", AS_OF, statuses), set(), rel, population_source="customers")
    snap = {(r["tenant_id"], r["customer_id"]): r for r in run.run_to_snapshot({"publication_id": "p", "publication_sequence": 1, "materialization_id": "m"})}
    for key, lrow in by_key.items():
        for col in feats:
            assert snap[key][col] == lrow[col], (key, col, snap[key][col], lrow[col])


def _compare(spark, project, legacy, legacy_table, views):
    """Run the comparison query, with each real table name replaced by the test's view of it."""
    from featlas_reverse.compare import comparison_sql

    rows = [{k: (datetime.fromisoformat(v.replace("Z", "+00:00")).replace(tzinfo=None) if k == "feature_ts" else v) for k, v in r.items() if not k.startswith("fl_state_")} for r in legacy]
    spark.createDataFrame(rows).createOrReplaceTempView("cmp_legacy")
    out = comparison_sql(project, legacy_table, "feature_ts", ["tenant_id", "customer_id"], AS_OF)
    assert not {w for w in ("CREATE", "MERGE", "INSERT", "UPDATE", "DELETE", "SET") if f"\n{w} " in out["sql"]}
    sql = out["sql"]
    for table, view in {**views, legacy_table: "cmp_legacy"}.items():
        sql = sql.replace(".".join(f"`{x}`" for x in table.split(".")), view)
    [row] = spark.sql(sql).collect()
    row = row.asDict()
    assert {c for c in row if c.startswith("mismatched_")} == {f"mismatched_{c}" for c in out["columns"]}
    return row


@pytest.mark.parametrize("split", [False, True])
def test_one_query_compares_the_legacy_table_with_a_draft_before_anything_is_built(spark, inputs, split):
    out, legacy = _draft(spark, inputs, ORDERS)
    descs = inputs[2]
    views = _register(spark, descs, ORDERS, CUSTOMERS)
    project = out["project"]
    if split:
        project = apply_split(project, "customer_wide", analyze_split(project, "customer_wide", descs["customer_wide"])["strategies"][0]["assignment"])["project"]
    good = _compare(spark, project, legacy, "main.features.customer_wide", views)
    assert good["rows_compared"] == 3
    assert not {k: v for k, v in good.items() if k != "rows_compared" and v}, good
    # A wrong value, and a customer the old table never had.
    wrong = [dict(r) for r in legacy if r["customer_id"] != "c2"]
    wrong[0]["orders_30d"] += 1
    bad = _compare(spark, project, wrong, "main.features.customer_wide", views)
    assert {k: v for k, v in bad.items() if k in ("mismatched_orders_30d", "missing_in_legacy", "missing_in_new") or v and k.startswith("mismatched_")} == {"mismatched_orders_30d": 1, "missing_in_legacy": 1, "missing_in_new": 0}


def test_joins_drafted_as_one_table_reproduce_legacy_outputs(spark, inputs):
    """decisions.joins.as = table: features read one persisted table, as Feature Views need."""
    _, _, descs = inputs
    analysis = analyze_sql(JOIN_SQL)
    views = _register(spark, descs, ORDERS, CUSTOMERS)
    for name, desc, rows in (("legacy_channels", CHANNELS_DESC, CHANNELS), ("legacy_policy", POLICY_DESC, POLICY)):
        register_source(spark, name, {"columns": [{"physical": c["name"], "logical": c["name"], "type": {"string": "STRING", "timestamp": "TIMESTAMP", "double": "DOUBLE"}[c["type"]]} for c in desc["columns"]]}, rows)
    views.update({"main.sales.channels": "legacy_channels", "main.sales.tenant_policy": "legacy_policy"})
    legacy = legacy_sample(spark, analysis, views, AS_OF)
    target = {"table": "main.features.customer_joined", "columns": [{"name": n, "type": t} for n, t in (
        ("tenant_id", "string"), ("customer_id", "string"), ("feature_ts", "timestamp"), ("orders_30d", "bigint"),
        ("online_orders_30d", "bigint"), ("weighted_spend_30d", "double"), ("last_channel_group", "string"))]}
    sources = {d["table"]: d for d in (descs["orders"], descs["customers"], CHANNELS_DESC, POLICY_DESC)}
    out = draft_spec(target, analysis, sources, {"entity": {"tenant_key": None}, "joins": {"as": "table"}})
    p = out["project"]
    v = featlas.validate(to_yaml(p))
    assert v["passed"], [(d["path"], d["message"]) for d in v["report"]["diagnostics"] if d["severity"] == "error"]
    assert featlas.Project(to_yaml(p)).run_fixtures()["summary"]["failed"] == 0
    [joined] = [s for s in p["sources"] if s.get("persisted_join")]
    assert joined["persisted_join"] == {"base": "orders", "relationships": ["orders_to_channels", "orders_to_tenant_policy"]}
    assert {c["name"] for c in joined["columns"]} >= {"channel_group", "multiplier", "amount_cents"}
    assert next(c for c in joined["columns"] if c["name"] == "channel_group")["nullable"], "a LEFT JOIN can leave it empty"
    for f in p["features"]:
        assert not f["transform"]["joins"] and [i["source"] for i in f["inputs"]] == ["orders_joined"]
        assert {x["source"] for x in f["lineage"]["sources"]} == {"orders_joined", "customers"}
    assert any(a["decision"] == "joins.as" and "main.features.orders_joined" in a["why"] for a in out["report"]["assumptions"])
    row = _compare(spark, p, legacy, "main.features.customer_joined", views)
    assert row["rows_compared"] == 3 and not {k: x for k, x in row.items() if k != "rows_compared" and x}, row


def test_a_joined_column_named_like_one_of_the_base_table_gets_a_name_of_its_own():
    sql = """SELECT o.customer_id, :as_of AS feature_ts, COUNT(*) FILTER (WHERE c.status = 'open') AS a, COUNT(*) FILTER (WHERE o.status = 'open') AS b
      FROM m.s.orders o LEFT JOIN m.s.cards c ON c.card_id = o.card_id
      WHERE o.at >= :as_of - INTERVAL 1 DAY AND o.at < :as_of GROUP BY o.customer_id"""
    d = lambda t, pk, *cols: {"table": t, "primary_key": [pk], "columns": [{"name": c, "type": "timestamp" if c.endswith("at") else "bigint" if len(c) == 1 else "string", "nullable": c == "status"} for c in cols]}  # noqa: E731
    out = draft_spec(d("m.f.wide", "customer_id", "customer_id", "a", "b"), analyze_sql(sql), {x["table"]: x for x in (
        d("m.s.orders", "order_id", "order_id", "customer_id", "card_id", "status", "at"), d("m.s.cards", "card_id", "card_id", "status", "updated_at"),
        d("m.s.customers", "customer_id", "customer_id", "created_at"))}, {"joins": {"as": "table"}})
    assert out["project"], out["report"]["questions"]
    f = {x["id"].split(".")[1]: x["transform"]["filter"]["args"][0] for x in out["project"]["features"]}
    assert (f["a"]["input"], f["a"]["column"], f["b"]["column"]) == ("orders_joined", "cards_status", "status")
    v = featlas.validate(to_yaml(out["project"]))
    assert v["passed"], [(d["path"], d["message"]) for d in v["report"]["diagnostics"] if d["severity"] == "error"]


def _small(sql, *columns, **decisions):
    d = lambda t, pk, *cols: {"table": t, "primary_key": [pk], "columns": [{"name": c, "type": "timestamp" if c.endswith("at") else "double" if c == "r" else "bigint" if len(c) == 1 else "string", "nullable": c == "status"} for c in cols]}  # noqa: E731
    out = draft_spec(d("m.f.wide", "customer_id", "customer_id", *columns), analyze_sql(sql), {x["table"]: x for x in (
        d("m.s.orders", "order_id", "order_id", "customer_id", "card_id", "status", "at"), d("m.s.cards", "card_id", "card_id", "status", "updated_at"),
        d("m.s.customers", "customer_id", "customer_id", "created_at"))}, decisions)
    assert out["project"], out["report"]["questions"]
    return out


def test_cases_of_a_feature_built_on_one_that_joins_follow_it_to_the_joined_table():
    row = {"order_id": "o1", "customer_id": "c1", "card_id": "k1", "status": "open", "at": "2026-05-31T12:00:00Z"}
    sample = {"as_of": AS_OF, "legacy_rows": [{"customer_id": "c1", "a": 1, "b": 1, "r": 1.0, **{f"fl_state_{c}": "ok" for c in "abr"}}], "source_rows": {
        "orders": [row], "cards": [{"card_id": "k1", "status": "open", "updated_at": "2026-01-01T00:00:00Z"}], "customers": [{"customer_id": "c1", "created_at": "2026-01-01T00:00:00Z"}]}}
    out = _small("""SELECT o.customer_id, :as_of AS feature_ts, COUNT(*) FILTER (WHERE c.status = 'open') AS a, COUNT(*) AS b,
        a / NULLIF(b, 0) AS r
      FROM m.s.orders o LEFT JOIN m.s.cards c ON c.card_id = o.card_id
      WHERE o.at >= :as_of - INTERVAL 1 DAY AND o.at < :as_of GROUP BY o.customer_id""", "a", "b", "r", joins={"as": "table"}, samples=[sample])
    r = next(f for f in out["project"]["features"] if f["id"].endswith(".r"))
    assert {d["feature"].split(".")[1] for d in r["dependencies"]} == {"a", "b"}
    ran = featlas.Project(to_yaml(out["project"])).run_fixtures()
    assert ran["summary"]["failed"] == 0, ran
    cases = [c["id"] for s in out["project"]["acceptance_suites"] for c in s["cases"]]
    # The samples' rows are from before the join: only "b", which reads no joined table, can use them.
    assert cases == ["a_empty_population", "b_empty_population", "r_empty_population", "b_characterization_0"]
    assert any(a["decision"] == "samples" for a in out["report"]["assumptions"])


def test_the_comparison_leaves_text_in_the_definitions_as_it_is(spark):
    from featlas_reverse.compare import comparison_sql

    texts = [":as_of", ":publication_id", "it's :as_of", "-- :as_of", ":other"]
    columns = "abcde"
    quoted = [t.replace("'", "\\'") for t in texts]
    p = _small("SELECT o.customer_id, :as_of AS feature_ts, " + ", ".join(f"COUNT(*) FILTER (WHERE o.status = '{t}') AS {c}" for c, t in zip(columns, quoted))
               + " FROM m.s.orders o WHERE o.at >= :as_of - INTERVAL 1 DAY AND o.at < :as_of GROUP BY o.customer_id", *columns)["project"]
    at = datetime(2026, 5, 31, 12)
    spark.createDataFrame([(f"o{i}", "c1", "k", t, at) for i, t in enumerate(texts)], "order_id string, customer_id string, card_id string, status string, at timestamp").createOrReplaceTempView("txt_orders")
    spark.createDataFrame([("c1", datetime(2026, 1, 1))], "customer_id string, created_at timestamp").createOrReplaceTempView("txt_customers")
    spark.createDataFrame([("c1", datetime(2026, 6, 1), *[1] * 5)], "customer_id string, feature_ts timestamp, a bigint, b bigint, c bigint, d bigint, e bigint").createOrReplaceTempView("txt_wide")
    sql = comparison_sql(p, "m.f.wide", "feature_ts", ["customer_id"], AS_OF)["sql"]
    for table, view in {"m.s.orders": "txt_orders", "m.s.customers": "txt_customers", "m.f.wide": "txt_wide"}.items():
        sql = sql.replace(".".join(f"`{x}`" for x in table.split(".")), view)
    [row] = spark.sql(sql).collect()
    row = row.asDict()
    assert row.pop("rows_compared") == 1 and {f"mismatched_{c}" for c in columns} <= set(row)
    assert not any(row.values()), row


def test_partial_table_names_are_completed_and_nullable_keys_assumed_filled():
    """As catalogs have it: the SQL names tables from its own schema, and keys are left nullable."""
    a = analyze_sql("""SELECT o.customer_id, COUNT(*) AS n FROM orders o JOIN crm.cards c ON c.card_id = o.card_id
      WHERE o.at >= :as_of - INTERVAL 1 DAY AND o.at < :as_of GROUP BY o.customer_id""", schema="m.s")
    assert list(a.tables.values()) == ["m.s.orders", "m.crm.cards"]
    assert analyze_sql("SELECT customer_id, COUNT(*) AS n FROM x.y.z GROUP BY customer_id", schema="m.s").tables == {"z": "x.y.z"}
    desc = lambda t, pk, *cols: {"table": t, "primary_key": [pk], "columns": [{"name": c, "type": "timestamp" if c.endswith("at") else "bigint" if c == "n" else "string"} for c in cols]}  # noqa: E731
    out = draft_spec(desc("m.s.wide", "customer_id", "customer_id", "n"),
                     analyze_sql("SELECT customer_id, COUNT(*) AS n FROM orders WHERE at >= :as_of - INTERVAL 1 DAY AND at < :as_of GROUP BY customer_id", schema="m.s"),
                     {x["table"]: x for x in (desc("m.s.orders", "order_id", "order_id", "customer_id", "at"), desc("m.s.customers", "customer_id", "customer_id", "created_at"))})
    v = featlas.validate(to_yaml(out["project"]))
    assert v["passed"], [(x["path"], x["message"]) for x in v["report"]["diagnostics"] if x["severity"] == "error"]
    assert {x["decision"]: x["value"] for x in out["report"]["assumptions"] if x["decision"].endswith("never_null")} == {
        "sources.m.s.orders.never_null": "order_id, at", "sources.m.s.customers.never_null": "customer_id, created_at"}
