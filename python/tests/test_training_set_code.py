"""FE Atlas 0.3.0 objects from Python: generated ``create_training_set`` code (run against
stand-in Databricks and Spark objects), the platform-neutral persisted-join SQL (run in SQLite
on the example's sample rows) and ``Project.upgrade``."""

from __future__ import annotations

import sqlite3
import sys
import types
from pathlib import Path

import featlas
from featlas import Project

ROOT = Path(__file__).resolve().parents[2]
EXAMPLE = ROOT / "examples" / "persisted_join" / "customer_orders.yaml"
sys.path.insert(0, str(EXAMPLE.parent))
import build  # noqa: E402  (the example's generator: sample rows and expected lineage)


class _Col:
    def __init__(self, name):
        self.name, self.alias_name = name, name

    def alias(self, name):
        self.alias_name = name
        return self


class _Frame:
    def __init__(self, table):
        self.table, self.columns = table, None

    def select(self, *cols):
        self.columns = [(c.name, c.alias_name) for c in cols]
        return self


class _Spark:
    def table(self, name):
        return _Frame(name)


class _Fe:
    def create_training_set(self, **kwargs):
        self.kwargs = kwargs
        return kwargs


def _stub(monkeypatch):
    fe_mod = types.ModuleType("databricks.feature_engineering")
    fe_mod.FeatureEngineeringClient = _Fe
    db = types.ModuleType("databricks")
    db.feature_engineering = fe_mod
    functions = types.ModuleType("pyspark.sql.functions")
    functions.col = _Col
    sql = types.ModuleType("pyspark.sql")
    sql.functions = functions
    pyspark = types.ModuleType("pyspark")
    pyspark.sql = sql
    for name, mod in (("databricks", db), ("databricks.feature_engineering", fe_mod), ("pyspark", pyspark),
                      ("pyspark.sql", sql), ("pyspark.sql.functions", functions)):
        monkeypatch.setitem(sys.modules, name, mod)


def test_generated_training_set_reads_the_spine_and_the_feature_views(monkeypatch):
    _stub(monkeypatch)
    g = Project(EXAMPLE.read_text()).generate("customer_orders_databricks")
    code = g["files"]["databricks/training_sets/churn_training.py"]
    ns: dict = {}
    exec(compile(code, "churn_training.py", "exec"), ns)
    features = {f["feature"]: object() for f in build.TRAINING_SET["features"]}
    fe = _Fe()
    out = ns["create_training_set"](features, fe=fe, spark=_Spark())
    spine = out["df"]
    assert spine.table == "`main`.`ml`.`churn_labels`"
    # Spine columns renamed to the Feature Views' entity and timeseries columns.
    assert spine.columns == [("customer_id", "customer_id"), ("prediction_at", "ordered_at"), ("churned", "churned")]
    assert out["features"] == [features[f["feature"]] for f in build.TRAINING_SET["features"]]
    assert out["label"] == "churned" and out["exclude_columns"] == ["customer_id", "ordered_at"]


def test_plain_persisted_join_sql_builds_the_feature_table_rows():
    j = Project(EXAMPLE.read_text()).persisted_join_sql("customer_orders")
    db = sqlite3.connect(":memory:")
    db.execute('CREATE TABLE "orders" (order_id, customer_id, ordered_at, amount)')
    db.execute('CREATE TABLE "customers" (customer_id, registered_at, segment)')
    for r in build.ORDER_ROWS:
        db.execute('INSERT INTO "orders" VALUES (?, ?, ?, ?)', (r["order_id"], r["customer_id"], r["ordered_at"], r["amount"]))
    for r in build.CUSTOMER_ROWS:
        db.execute('INSERT INTO "customers" VALUES (?, ?, ?)', (r["customer_id"], r["registered_at"], r["segment"]))
    db.execute('INSERT INTO "orders" VALUES (?, ?, ?, ?)', ("o7", "c9", "2026-06-02T00:00:00Z", 1.0))  # unknown customer
    cur = db.execute(j["sql"])
    names = [c[0] for c in cur.description]
    got = {r[0]: dict(zip(names, r)) for r in cur.fetchall()}
    for r in build.ORDER_ROWS:
        assert got[r["order_id"]] == r, (got[r["order_id"]], r)
    assert got["o7"]["customer_segment"] is None, "left join keeps unmatched orders with a null segment"


def test_a_0_2_0_document_upgrades_to_0_3_0():
    old = Project.from_path(ROOT / "spec/feature-engineering-spec-v0.2.0/examples/01_fault_count.yaml")
    text = old.upgrade()
    assert 'spec_version: "0.3.0"' in text
    new = Project(text)
    assert new.hash()["logical"]["features"] == old.hash()["logical"]["features"]
    assert featlas.SPEC_VERSION in featlas.SUPPORTED_SPEC_VERSIONS
