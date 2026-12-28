"""Generated Snowflake code against the reference evaluator.

The generated Python runs with the real ``snowflake-ml-python``: its ``Feature``, its rules for a
``FeatureView`` and the SQL it writes for tiles and for a training set. Only the account is a
stand-in: the SQL is run in DuckDB (translated by sqlglot) on random rows, and every value is
compared with what the FE Atlas core computes for the same rows.

Not covered: a Snowflake account. How Snowflake runs this SQL, dynamic tables, permissions and
cost are unproven.
"""

from __future__ import annotations

import copy
import datetime as dt
import inspect
import json
import random
import re
from pathlib import Path

import pytest

yaml = pytest.importorskip("yaml")
duckdb = pytest.importorskip("duckdb")
sqlglot = pytest.importorskip("sqlglot")
pytest.importorskip("snowflake.ml.feature_store")

from snowflake.ml._internal.utils.sql_identifier import SqlIdentifier  # noqa: E402
from snowflake.ml.feature_store.feature_store import FeatureStore  # noqa: E402
from snowflake.ml.feature_store.feature_view import FeatureViewStatus, FeatureViewVersion  # noqa: E402
from snowflake.ml.feature_store.tile_sql_generator import TilingSqlGenerator  # noqa: E402
from snowflake.ml.version import VERSION as SNOWML  # noqa: E402

from featlas import Project, _native  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
EXAMPLE = ROOT / "examples" / "persisted_join" / "customer_orders.yaml"
DEPLOYMENT = "customer_orders_databricks"
START = dt.datetime(2026, 6, 1)


def column(name: str) -> dict:
    return {"kind": "column", "input": "customer_orders", "column": name}


def call(operator: str, *args: dict) -> dict:
    return {"kind": "call", "operator": operator, "args": list(args)}


def text(value: str) -> dict:
    return {"kind": "literal", "type": "string", "value": value}


def document() -> dict:
    """The example, with one more feature for every way a value can differ on Snowflake."""
    doc = yaml.safe_load(EXAMPLE.read_text(encoding="utf-8"))
    by_id = {f["id"]: f for f in doc["features"]}
    for d in doc["deployments"]:
        for b in d["source_bindings"]:
            b["location"]["namespace"][0] = "shop"
    fs = doc["feature_sets"][0]
    out = next(t for d in doc["deployments"] for t in d["output_targets"] if t["feature_set"] == fs["id"])

    def add(base: str, name: str, **change) -> None:
        f = copy.deepcopy(by_id[f"customer.{base}"])
        f["id"] = f"customer.{name}"
        f["name"] = name
        f["transform"].update(change.get("transform", {}))
        f["missingness"].update(change.get("missingness", {}))
        f["time"]["window"].update(change.get("window", {}))
        f.setdefault("quality", {})["checks"] = []
        f["output"]["nullable"] = True
        f["output"]["constraints"] = {}
        if "filter" in change.get("transform", {}):
            used = ["amount", "customer_segment"]
            f["inputs"][0]["columns"] = sorted({*f["inputs"][0]["columns"], *used})
            f["lineage"]["sources"] += [{"source": "customer_orders", "column": c, "roles": ["filter"], "description": "Filter."} for c in used]
        doc["features"].append(f)
        ref = {"id": f["id"], "version": f["version"]}
        fs["features"].append({**copy.deepcopy(fs["features"][0]), **ref})
        out["feature_mapping"].append({"feature": f["id"], "version": f["version"], "column": name, "state_column": f"{name}_state"})
        doc["training_sets"][0]["features"].append({"feature": f["id"], "version": f["version"]})

    hour, zero = {"lookback_seconds": 3600}, {"empty": {"action": "value", "value": 0.0}}
    add("order_amount_7d", "amount_1h_or_zero", window=hour, missingness=zero)
    add("max_order_amount_7d", "smallest_90m", transform={"operation": "min"}, window={"lookback_seconds": 5400})
    add("max_order_amount_7d", "largest_1h_or_zero", window=hour, missingness=zero)
    add("order_amount_7d", "mean_1h", transform={"operation": "mean"}, window=hour)
    add("order_count_7d", "count_1h_or_null", window=hour, missingness={"empty": {"action": "null"}})
    add("last_order_amount_7d", "first_1d", window={"lookback_seconds": 86400},
        transform={"order_by": [{"input": "customer_orders", "column": "ordered_at", "direction": "asc"}]})
    add("last_order_amount_7d", "last_1h_or_zero", window=hour, missingness=zero)
    add("order_count_7d", "small_or_unknown_1d", window={"lookback_seconds": 86400}, transform={"filter": call(
        "or", call("is_null", column("customer_segment")),
        call("and", call("not", call("equal", column("customer_segment"), text("it's"))),
             call("less_than", column("amount"), {"kind": "literal", "type": "number", "value": 20.5})))})
    add("order_amount_7d", "amount_day_before", window={"lookback_seconds": 86400, "offset_seconds": 86400})
    return doc


def rows(rng: random.Random, customers: int, orders: int) -> list[dict]:
    """Orders over nine days, many on the edges of minutes, hours and days, with nulls."""
    out, used = [], set()
    while len(out) < orders:
        c = f"c{rng.randrange(customers)}"
        step = rng.choice([1, 60, 3600, 86400])
        at = START + dt.timedelta(seconds=rng.randrange(9 * 86400) // step * step)
        if step == 1 and rng.random() < 0.3:
            at += dt.timedelta(microseconds=rng.randrange(1_000_000))
        if (c, at) in used:  # the spec does not allow a tie for the latest value
            continue
        used.add((c, at))
        out.append({"order_id": f"o{len(out)}", "customer_id": c, "ordered_at": at,
                    "amount": rng.choice([None, round(rng.uniform(-5, 60), 2), float(rng.randrange(50))]),
                    "customer_segment": rng.choice([None, "business", "it's", "home"])})
    return out


def edges(time: dt.datetime, customer: str) -> list[dict]:
    """Orders on each side of the edges of every window that ends at a time."""
    hour, second = dt.timedelta(hours=1), dt.timedelta(seconds=1)
    at = sorted({time - back + side for back in (0 * hour, hour, 1.5 * hour, 24 * hour, 48 * hour, 168 * hour) for side in (-second, 0 * second)})
    return [{"order_id": f"e{i}", "customer_id": customer, "ordered_at": t, "amount": 2.0 ** (i - 6), "customer_segment": "business"} for i, t in enumerate(at)]


def iso(t: dt.datetime) -> str:
    return t.isoformat() + "Z"


class Frame:
    """What the generated code uses of a Snowpark DataFrame."""

    def __init__(self, sql: str):
        self.sql = sql
        self.queries = {"queries": [sql]}
        self.columns = [e.alias_or_name.upper() for e in sqlglot.parse_one(sql, read="snowflake").selects]

    def select_expr(self, *exprs: str) -> "Frame":
        return Frame(f"SELECT {', '.join(exprs)} FROM ({self.sql})")


def to_duckdb(sql: str) -> str:
    """Snowflake SQL for DuckDB: translated by sqlglot, but for objects and lists, which are done here.

    An object that keeps its null is a struct (neither is null itself), and lists count from 1."""
    sql = re.sub(r"OBJECT_CONSTRUCT_KEEP_NULL\('v', (CAST\(\w+ AS FLOAT\)|\w+)\)", r"KEPT(\1)", sql)
    sql = re.sub(r"(\w+)\[0\]:v", r"FIRST_OF(\1)", sql)
    out = sqlglot.parse_one(sql, read="snowflake").sql(dialect="duckdb")
    out = re.sub(r"KEPT\((CAST\(\w+ AS DOUBLE\)|\w+)\)", r"{'v': \1}", out)
    out = re.sub(r"FIRST_OF\((\w+)\)", r"\1[1].v", out)
    return re.sub(r" CROSS JOIN UNNEST\(INPUT => ([\w.]+)\) AS flat\(SEQ, KEY, PATH, INDEX, VALUE, THIS\)",
                  r' LATERAL (SELECT UNNEST(\1) AS "VALUE", GENERATE_SUBSCRIPTS(\1, 1) - 1 AS "INDEX") AS flat', out)


class Account:
    """The session and the store, with a DuckDB database for the account."""

    def __init__(self, con):
        self.con = con
        self.store = object.__new__(FeatureStore)  # its own code for the query, without an account

    def sql(self, text: str) -> Frame:
        return Frame(text)

    def register_entity(self, entity) -> None:
        self.entity = entity

    def register_feature_view(self, view, version: str, *, overwrite: bool = False):
        assert view.is_tiled and not view.is_streaming
        view._version, view._status = FeatureViewVersion(version), FeatureViewStatus.ACTIVE
        view._database, view._schema = SqlIdentifier("SHOP"), SqlIdentifier("MAIN")
        tiles = TilingSqlGenerator(view.feature_df.sql, [str(k) for e in view.entities for k in e.join_keys], view.timestamp_col,
                                   view.feature_granularity, view.aggregation_specs, SNOWML).generate()
        self.con.execute(f'CREATE TABLE {view.fully_qualified_name()} AS {to_duckdb(tiles)}')
        return view

    def generate_training_set(self, spine_df, features, *, spine_timestamp_col, spine_label_cols, join_method) -> Frame:
        inspect.signature(FeatureStore.generate_training_set).bind(
            self.store, spine_df, features, spine_timestamp_col=spine_timestamp_col, spine_label_cols=spine_label_cols, join_method=join_method)
        columns = [", ".join(s.get_sql_column_name() for s in v.aggregation_specs) for v in features]
        return Frame(self.store._build_cte_query(features, columns, spine_df.sql, SqlIdentifier(spine_timestamp_col), False, False, True))


def load(code: str, name: str) -> dict:
    ns: dict = {}
    exec(compile(code, name, "exec"), ns)
    return ns


def reference(doc: dict, orders: list[dict], customers: list[str], times: list[dt.datetime]) -> dict:
    """{(feature, customer, time): value}, worked out by the FE Atlas core."""
    doc = copy.deepcopy(doc)
    suite = doc["acceptance_suites"][0]
    context = copy.deepcopy(suite["cases"][0]["context"])
    for s in context["source_status"]:
        s["coverage_end"] = "2026-12-31T00:00:00Z"
    rows = {"customers": [{"customer_id": c, "registered_at": "2026-02-01T00:00:00Z", "segment": None} for c in customers],
            "customer_orders": [{**o, "ordered_at": iso(o["ordered_at"])} for o in orders]}
    out = {}
    for f in doc["features"]:
        for t in times:
            # One case to a document: each call reads the whole of it.
            suite["cases"] = [{"id": "random", "name": "random", "description": "Random rows.", "feature": {"id": f["id"], "version": f["version"]},
                               "as_of": iso(t), "population_rows": [{"customer_id": c} for c in customers], "source_rows": rows,
                               "context": context, "expected": {"rows": []}}]
            for row in json.loads(_native.evaluate_case(json.dumps(doc).encode(), "json", "random"))["result"]["actual_rows"]:
                out[f["id"].removeprefix("customer."), row["entity_keys"]["customer_id"], t] = row["value"]
    return out


@pytest.mark.parametrize("seed", range(3))
def test_every_value_is_the_reference_value_at_the_start_of_the_minute(seed):
    rng = random.Random(seed)
    doc = document()
    files = Project(json.dumps(doc), "json").snowflake_code(DEPLOYMENT)
    names = [f["id"].removeprefix("customer.") for f in doc["features"]]
    orders, customers = rows(rng, 3, 70), ["c0", "c1", "c2", "edges", "nobody"]
    # Row times: with orders on the edges of the windows, just after an order, and anywhere.
    exact = [START + dt.timedelta(days=8, hours=1)]
    orders += edges(exact[0], "edges")
    after = [o["ordered_at"] + dt.timedelta(seconds=rng.choice([0, 1, 59, 60, 3600])) for o in rng.sample(orders, 5)]
    times = [*exact, *after, START + dt.timedelta(seconds=rng.randrange(9 * 86400))]

    con = duckdb.connect()
    con.execute("ATTACH ':memory:' AS shop; CREATE SCHEMA shop.features; CREATE SCHEMA shop.ml")
    con.execute("CREATE TABLE shop.features.customer_orders (order_id VARCHAR, customer_id VARCHAR, ordered_at TIMESTAMP, amount DOUBLE, customer_segment VARCHAR)")
    con.executemany("INSERT INTO shop.features.customer_orders VALUES (?, ?, ?, ?, ?)", [list(o.values()) for o in orders])
    con.execute("CREATE TABLE shop.ml.churn_labels (customer_id VARCHAR, prediction_at TIMESTAMP, label_known_at TIMESTAMP, churned BOOLEAN)")
    con.executemany("INSERT INTO shop.ml.churn_labels VALUES (?, ?, NULL, true)", [[c, t] for c in customers for t in times])

    account = Account(con)
    views = load(files["snowflake/customer_order_features/create_features.py"], "create_features.py")["create_features"](account, account)
    training = load(files["snowflake/training_sets/churn_training.py"], "churn_training.py")["create_training_set"](account, account, views)
    got = con.execute(to_duckdb(training.sql)).fetchall()
    assert [c[0].lower() for c in con.description] == ["customer_id", "prediction_at", "churned", *names]
    assert len(got) == len(customers) * len(times)

    want = reference(doc, orders, customers, sorted({t.replace(second=0, microsecond=0) for t in times}))
    wrong, checked = [], 0
    for customer, at, _, *values in got:
        for name, value in zip(names, values, strict=True):
            expected = want[name, customer, at.replace(second=0, microsecond=0)]
            checked += 1
            if (value is None) != (expected is None) or (value is not None and abs(float(value) - expected) > 1e-9 * max(1.0, abs(expected))):
                wrong.append((name, customer, at, float(value) if value is not None else None, expected))
    assert not wrong, f"{len(wrong)} of {checked}: {wrong[:8]}"
    assert checked == len(got) * len(names) and {v for v in want.values()} >= {None, 0}


def test_what_snowflake_would_get_wrong_is_left_out_with_the_reason():
    doc = document()
    by_name = {f["id"].removeprefix("customer."): f for f in doc["features"]}
    by_name["mean_1h"]["time"]["window"]["lookback_seconds"] = 90
    by_name["order_amount_7d"]["time"]["window"]["lower"] = "exclusive"
    by_name["first_1d"]["missingness"]["empty"] = {"action": "error"}
    by_name["max_order_amount_7d"]["transform"]["value"] = call("absolute", column("amount"))
    files = Project(json.dumps(doc), "json").snowflake_code(DEPLOYMENT)
    mapping = json.loads(files["snowflake/customer_order_features/feature_views.json"])
    left_out = {f["column"]: f["reasons"] for f in mapping["features"] if f["api"] == "none"}
    assert left_out == {
        "mean_1h": ["the window is not a whole number of minutes, the smallest step Snowflake has"],
        "order_amount_7d": ["the window is not [as_of - lookback, as_of), the only kind Snowflake has"],
        "first_1d": ["must fail where there are no rows, which a feature view cannot"],
        "max_order_amount_7d": ["the value is an expression, or comes from another input (only a plain column maps)"],
    }
    code = files["snowflake/customer_order_features/create_features.py"]
    made, notes = code.split("# Not generated")
    assert all(f'"{name}":' not in made and f"customer.{name}@" in notes for name in left_out)
    # A training set with a feature missing would be a different training set.
    assert "snowflake/training_sets/churn_training.py" not in files
    reasons = json.loads(files["snowflake/training_sets/churn_training.json"])["reasons"]
    assert len(reasons) == 4 and all("is not a feature view" in r for r in reasons)


def test_names_are_found_the_way_snowflake_keeps_them():
    doc = document()
    binding = next(b for d in doc["deployments"] for b in d["source_bindings"] if b["source"] == "customer_orders")
    binding["location"].update(namespace=["shop", "Raw Data"], name="order")
    binding["column_mapping"].update(amount="OrderAmount")
    code = Project(json.dumps(doc), "json").snowflake_code(DEPLOYMENT)["snowflake/customer_order_features/create_features.py"]
    assert 'FROM shop."Raw Data"."ORDER"' in code
    assert 'CAST("OrderAmount" AS FLOAT) AS ORDERAMOUNT' in code
    assert "  ordered_at AS FEATURE_EVENT_AT" in code
