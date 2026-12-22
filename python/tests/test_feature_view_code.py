"""Generated ``create_features.py`` (FE Atlas issue #6) builds the same Feature View definitions
as ``featlas_databricks.feature_views.build`` (the builder the live platform run verified), using
stand-in Databricks classes so no workspace or SDK is needed."""

from __future__ import annotations

import sys
import types
from pathlib import Path

from featlas import Project

ROOT = Path(__file__).resolve().parents[2]
EXAMPLE = ROOT / "examples" / "persisted_join" / "customer_orders.yaml"
NAMES = ["AggregationFunction", "DeltaTableSource", "RollingWindow", "Feature", "Count", "Sum", "Avg", "Min", "Max", "First", "Last"]


class _Rec:
    """Records constructor arguments; equal when the class and arguments are equal."""

    def __init__(self, *args, **kwargs):
        self.args, self.kwargs = args, kwargs

    def __eq__(self, other):
        return type(self).__name__ == type(other).__name__ and self.args == other.args and self.kwargs == other.kwargs

    def __repr__(self):
        return f"{type(self).__name__}{self.args}{self.kwargs}"


def _fake_sdk(monkeypatch):
    entities = types.ModuleType("databricks.feature_engineering.entities")
    for n in NAMES:
        setattr(entities, n, type(n, (_Rec,), {}))
    fe_mod = types.ModuleType("databricks.feature_engineering")
    fe_mod.FeatureEngineeringClient = object
    fe_mod.entities = entities
    db = types.ModuleType("databricks")
    db.feature_engineering = fe_mod
    for name, mod in (("databricks", db), ("databricks.feature_engineering", fe_mod), ("databricks.feature_engineering.entities", entities)):
        monkeypatch.setitem(sys.modules, name, mod)
    return entities


class _Client:
    def __init__(self):
        self.calls = []

    def create_feature(self, **kwargs):
        self.calls.append(kwargs)
        return kwargs


def test_generated_create_features_matches_the_verified_builder(monkeypatch):
    entities = _fake_sdk(monkeypatch)
    g = Project(EXAMPLE.read_text()).generate("customer_orders_databricks")
    code = g["files"]["databricks/customer_order_features/create_features.py"]
    mapping = g["feature_views"]["customer_order_features"]
    ns: dict = {}
    exec(compile(code, "create_features.py", "exec"), ns)  # defines create_features only
    client = _Client()
    created = ns["create_features"](fe=client, catalog="cat", schema="sch")
    assert len(client.calls) == 5 and set(created) == {f["feature"] for f in mapping["features"]}

    from featlas_databricks import feature_views as fvm

    expected = fvm.build(mapping)  # Feature(source=..., entity=..., timeseries_column=..., function=..., name=...)
    for fid, call in created.items():
        want = expected[fid].kwargs
        assert call["catalog_name"] == "cat" and call["schema_name"] == "sch"
        for k in ("source", "entity", "timeseries_column", "function", "name"):
            assert call[k] == want[k], (fid, k, call[k], want[k])
    assert isinstance(created["customer.order_count_7d"]["function"], entities.AggregationFunction)
