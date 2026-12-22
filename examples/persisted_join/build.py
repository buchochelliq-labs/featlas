"""Build ``customer_orders.yaml``: feature views over a persisted-join feature table.

The production shape this example shows (FE Atlas issue #8):

1. Sources: ``orders`` is built by a dbt model (``stg_orders``, recorded as tool-neutral
   ``build`` provenance); ``customers`` is a plain
   existing table that no dbt project builds.
2. Feature table: feature views cannot join tables, so the join of orders with customers is
   persisted into ``customer_orders`` (built by the dbt model ``customer_orders``). In the spec
   it is a source whose column lineage names the original sources (``orders.amount``,
   ``customers.segment``), so FE Atlas can explain lineage back through both steps.
3. Feature views: windowed aggregations over ``customer_orders`` (count, sums, max, latest
   value) with ``feature_api: feature_views``, so the Databricks adapter generates
   ``fe.create_feature`` calls for them.
4. Training sets read them point-in-time (each feature is evaluated as of a row's time).

The first draft comes from ``featlas_reverse`` (the SQL below is what the dbt-built table is
aggregated with); this script then adds the raw sources, their lineage and the dbt metadata.
The expected values in the acceptance cases were worked out by hand from the sample rows below
(see the comments next to them), not copied from the evaluator.

Run from the repository root: ``python examples/persisted_join/build.py``.
"""

from __future__ import annotations

import copy
from pathlib import Path

from featlas_reverse import describe
from featlas_reverse.analyze import analyze_sql
from featlas_reverse.draft import draft_spec, to_yaml

HERE = Path(__file__).resolve().parent
EARLIEST = "2026-01-01T00:00:00Z"
AS_OF = "2026-06-08T00:00:00Z"

SQL = """
SELECT o.customer_id, :as_of AS feature_ts,
  COUNT(*) AS order_count_7d,
  SUM(o.amount) AS order_amount_7d,
  SUM(o.amount) FILTER (WHERE o.customer_segment = 'business') AS business_amount_7d,
  MAX(o.amount) AS max_order_amount_7d,
  MAX_BY(o.amount, o.ordered_at) AS last_order_amount_7d
FROM main.features.customer_orders o
WHERE o.ordered_at >= :as_of - INTERVAL 7 DAYS AND o.ordered_at < :as_of
GROUP BY o.customer_id
"""

ORDERS = {"table": "main.sales.orders", "primary_key": ["order_id"], "columns": [
    {"name": "order_id", "type": "string", "nullable": False}, {"name": "customer_id", "type": "string", "nullable": False},
    {"name": "ordered_at", "type": "timestamp", "nullable": False}, {"name": "amount", "type": "double"}]}
CUSTOMERS = {"table": "main.crm.customers", "primary_key": ["customer_id"], "columns": [
    {"name": "customer_id", "type": "string", "nullable": False}, {"name": "registered_at", "type": "timestamp", "nullable": False},
    {"name": "segment", "type": "string"}]}
CUSTOMER_ORDERS = {"table": "main.features.customer_orders", "primary_key": ["order_id"], "columns": [
    {"name": "order_id", "type": "string", "nullable": False}, {"name": "customer_id", "type": "string", "nullable": False},
    {"name": "ordered_at", "type": "timestamp", "nullable": False}, {"name": "amount", "type": "double"},
    {"name": "customer_segment", "type": "string"}]}

# Column lineage of the persisted join (0.3.0 explicit origins: {source, column}).
JOIN_LINEAGE = {
    "order_id": ("orders", "order_id", "Copied from the order."),
    "customer_id": ("orders", "customer_id", "Copied from the order (join key to customers)."),
    "ordered_at": ("orders", "ordered_at", "Copied from the order; the join keeps each order's time."),
    "amount": ("orders", "amount", "Copied from the order."),
    "customer_segment": ("customers", "segment", "Joined from customers on customer_id."),
}
# Tool-neutral build provenance (0.3.0). The tool happens to be dbt; the spec does not care.
BUILD = {
    "orders": {"tool": "dbt", "project": "shop", "reference": "model.shop.stg_orders", "depends_on": ["source.shop.raw.orders"]},
    "customer_orders": {"tool": "dbt", "project": "shop", "reference": "model.shop.customer_orders", "depends_on": ["model.shop.stg_orders"]},
}
RELATIONSHIP = {
    "id": "order_customer", "version": "1.0.0", "name": "Order to customer",
    "description": "Each order belongs to one customer; used by the persisted join only.", "owner": "example.data-platform",
    "from": {"source": "orders", "columns": ["customer_id"]}, "to": {"source": "customers", "columns": ["customer_id"]},
    "cardinality": "many_to_one", "join_type": "left", "null_keys": "unmatched", "unmatched": "preserve_null",
    "multiple_matches": "error", "temporal": {"mode": "none"},
}
# Training spine: one row per customer and prediction time, with the label observed later.
SPINE_COLUMNS = [
    ("customer_id", "string", False, "Customer the prediction is for."),
    ("prediction_at", "timestamp", False, "Prediction time; features are evaluated as of it."),
    ("label_known_at", "timestamp", False, "When the label became known (after the prediction)."),
    ("churned", "boolean", True, "Label: the customer churned within 30 days of prediction_at."),
]
TRAINING_SET = {
    "id": "churn_training", "version": "1.0.0", "name": "Churn training set",
    "description": "Customer churn labels with the order features as of each prediction time.", "owner": "example.ml",
    "entity": "customer",
    "spine": {"source": "churn_labels", "entity_keys": [{"entity_key": "customer_id", "column": "customer_id"}],
              "timestamp_column": "prediction_at", "labels": ["churned"]},
    "features": [{"feature": f"customer.{f}", "version": "1.0.0"} for f in
                 ("order_count_7d", "order_amount_7d", "business_amount_7d", "max_order_amount_7d", "last_order_amount_7d")],
}

# Sample: two customers, as of 2026-06-08T00:00Z (window [06-01T00:00, 06-08T00:00)).
CUSTOMER_ROWS = [
    {"customer_id": "c1", "registered_at": "2026-02-01T00:00:00Z", "segment": "business"},
    {"customer_id": "c2", "registered_at": "2026-03-01T00:00:00Z", "segment": "consumer"},
]
ORDER_ROWS = [
    # c1: three orders in the window, one before it, one at as_of (excluded: upper bound open).
    {"order_id": "o1", "customer_id": "c1", "ordered_at": "2026-05-31T23:59:59Z", "amount": 500.0, "customer_segment": "business"},
    {"order_id": "o2", "customer_id": "c1", "ordered_at": "2026-06-01T00:00:00Z", "amount": 10.0, "customer_segment": "business"},
    {"order_id": "o3", "customer_id": "c1", "ordered_at": "2026-06-03T12:00:00Z", "amount": 40.0, "customer_segment": "business"},
    {"order_id": "o4", "customer_id": "c1", "ordered_at": "2026-06-07T23:00:00Z", "amount": 25.5, "customer_segment": "business"},
    {"order_id": "o5", "customer_id": "c1", "ordered_at": "2026-06-08T00:00:00Z", "amount": 999.0, "customer_segment": "business"},
    # c2: one order in the window.
    {"order_id": "o6", "customer_id": "c2", "ordered_at": "2026-06-05T08:00:00Z", "amount": 7.25, "customer_segment": "consumer"},
]
# Worked by hand: c1 window rows o2, o3, o4 -> count 3, sum 75.5, business sum 75.5, max 40.0,
# latest (o4 at 06-07T23:00) 25.5. c2: o6 -> count 1, sum 7.25, business sum: no business rows,
# so the filtered window is empty (declared empty value), max 7.25, latest 7.25.
FEATURES = ["order_count_7d", "order_amount_7d", "business_amount_7d", "max_order_amount_7d", "last_order_amount_7d"]
EXPECTED = [
    {"customer_id": "c1", "order_count_7d": 3, "order_amount_7d": 75.5, "business_amount_7d": 75.5,
     "max_order_amount_7d": 40.0, "last_order_amount_7d": 25.5, **{f"fl_state_{f}": "ok" for f in FEATURES}},
    {"customer_id": "c2", "order_count_7d": 1, "order_amount_7d": 7.25, "business_amount_7d": None,
     "max_order_amount_7d": 7.25, "last_order_amount_7d": 7.25,
     **{f"fl_state_{f}": "ok" for f in FEATURES}, "fl_state_business_amount_7d": "empty"},
]


def build() -> tuple[dict, dict]:
    target = {"table": "main.features.customer_order_features", "columns": [
        {"name": "customer_id", "type": "string"}, {"name": "feature_ts", "type": "timestamp"},
        {"name": "order_count_7d", "type": "bigint"}, {"name": "order_amount_7d", "type": "double"},
        {"name": "business_amount_7d", "type": "double"}, {"name": "max_order_amount_7d", "type": "double"},
        {"name": "last_order_amount_7d", "type": "double"}]}
    sources = {t["table"]: copy.deepcopy(t) for t in (CUSTOMER_ORDERS, CUSTOMERS)}
    decisions = {
        "population": {"table": CUSTOMERS["table"], "event_time": "registered_at"},
        # The persisted join is written when each order is written: availability = event time,
        # the condition under which a Feature View computes the same value as the spec.
        "sources": {CUSTOMER_ORDERS["table"]: {"available_time": "ordered_at"}, CUSTOMERS["table"]: {"available_time": "registered_at"}},
        "feature_set": {"id": "customer_order_features"}, "earliest_as_of": EARLIEST,
        "target": {"table": target["table"]}, "deployment": {"id": "customer_orders_databricks"},
        "samples": [{"as_of": AS_OF, "source_rows": {"customer_orders": ORDER_ROWS, "customers": CUSTOMER_ROWS},
                     "legacy_rows": EXPECTED}],
    }
    out = draft_spec(describe.load(target), analyze_sql(SQL), sources, decisions)
    p = out["project"]
    assert p is not None, out["report"]
    return p, out["report"]


def finish(p: dict) -> dict:
    p["metadata"].update({
        "id": "customer_orders_example", "name": "Feature views over a persisted-join feature table",
        "description": "Orders (built by a transformation tool) joined with customers (plain table) are persisted into a feature table; "
                       "windowed feature views are defined on that table, and a training set reads them as of each prediction time. Synthetic example (FE Atlas spec 0.3.0).",
        "status": "draft", "tags": ["example", "persisted-join", "feature-views", "training-set"]})
    p["spec_version"] = "0.3.0"
    by_id = {s["id"]: s for s in p["sources"]}
    co = by_id["customer_orders"]
    co["description"] = "Orders joined with their customer's segment, persisted as a feature table (feature views cannot join tables)."
    co["lineage"]["description"] = "Persisted join of orders and customers."
    co["lineage"]["upstream_columns"] = [{"column": c, "origin": {"source": s_, "column": col}, "description": d} for c, (s_, col, d) in JOIN_LINEAGE.items()]
    co["persisted_join"] = {"base": "orders", "relationships": ["order_customer"]}
    # Raw source built by dbt: declared so lineage resolves; no feature reads it directly.
    orders = copy.deepcopy(co)
    del orders["persisted_join"]
    orders.update({"id": "orders", "name": "Orders", "description": "One row per order, staged from the shop's order system."})
    orders["columns"] = [c for c in co["columns"] if c["name"] != "customer_segment"]
    orders["lineage"] = {"description": "Staged orders from the shop's order system.", "code": None, "upstream_columns": [
        {"column": c["name"], "origin": f"shop_raw.orders.{c['name']}", "description": "Loaded from the raw orders table."} for c in orders["columns"]]}
    cu = by_id["customers"]
    cu["description"] = "Existing customer table; no build tool builds it."
    if not any(c["name"] == "segment" for c in cu["columns"]):
        cu["columns"].append({"name": "segment", "type": "string", "description": "Customer segment.", "nullable": True, "unit": None, "classification": "internal"})
        cu["lineage"]["upstream_columns"].append({"column": "segment", "origin": "crm.customers.segment", "description": "Maintained by the CRM."})
    for sid, b in BUILD.items():
        (orders if sid == "orders" else by_id[sid])["build"] = b
    labels = copy.deepcopy(cu)
    labels.update({"id": "churn_labels", "name": "Churn labels", "description": "Training spine: customer, prediction time and the churn label.",
                   "primary_key": ["customer_id", "prediction_at"]})
    labels["columns"] = [{"name": n, "type": t, "description": d, "nullable": nl, "unit": None, "classification": "internal"} for n, t, nl, d in SPINE_COLUMNS]
    labels["record_semantics"] = {"kind": "append_only", "logical_key": ["customer_id", "prediction_at"], "duplicate_policy": "collapse_identical"}
    labels["time"] = {**labels["time"], "event_time": "prediction_at", "available_time": "label_known_at"}
    labels["lineage"] = {"description": "Labels computed by the ML team.", "code": None, "upstream_columns": [
        {"column": n, "origin": f"ml.churn_labels.{n}", "description": d} for n, _, _, d in SPINE_COLUMNS]}
    p["relationships"] = [RELATIONSHIP]
    p["training_sets"] = [TRAINING_SET]
    sources = [orders, cu, co, labels]
    p["sources"] = sources
    # Fixture rows carry every column of the (extended) customers contract.
    seg = {r["customer_id"]: r["segment"] for r in CUSTOMER_ROWS}
    for case in p["acceptance_suites"][0]["cases"]:
        for row in case["source_rows"].get("customers", []):
            row["segment"] = seg[row["customer_id"]]
    d = p["deployments"][0]
    for b in d["source_bindings"]:
        b["column_mapping"] = {c["name"]: c["name"] for c in next(s for s in p["sources"] if s["id"] == b["source"])["columns"]}
    spine = copy.deepcopy(next(b for b in d["source_bindings"] if b["source"] == "customers"))
    spine.update({"source": "churn_labels", "column_mapping": {n: n for n, *_ in SPINE_COLUMNS}})
    spine["location"] = {**spine["location"], "namespace": ["main", "ml"], "name": "churn_labels"}
    d["source_bindings"].append(spine)
    # orders is not read by any feature; its binding names its table for the persisted-join SQL.
    ob = copy.deepcopy(spine)
    ob.update({"source": "orders", "column_mapping": {c["name"]: c["name"] for c in orders["columns"]}})
    ob["location"] = {**ob["location"], "namespace": ["main", "sales"], "name": "orders"}
    d["source_bindings"].append(ob)
    d["access"]["required_permissions"].append({"resource": "orders", "privilege": "read"})
    d["access"]["required_permissions"].append({"resource": "churn_labels", "privilege": "read"})
    d["adapters"][0]["configuration"]["feature_api"] = "feature_views"
    return p


if __name__ == "__main__":
    import json
    import sys
    project, report = build()
    project = finish(project)
    header = "# Generated by examples/persisted_join/build.py; edit that script, not this file.\n"
    (HERE / "customer_orders.yaml").write_text(header + to_yaml(project))
    (HERE / "drafting-report.json").write_text(json.dumps(report, indent=2) + "\n")
    print("wrote", HERE / "customer_orders.yaml", file=sys.stderr)
