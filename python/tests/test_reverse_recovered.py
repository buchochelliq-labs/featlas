"""featlas_reverse as an extractor: it writes recovered objects (featlas.recovered/v1) that the
Rust core checks, and its drafter now calls the core for the ported parts."""

from __future__ import annotations

import json
from pathlib import Path

import pytest

import featlas
from featlas_reverse import describe, recovered
from featlas_reverse.analyze import analyze_sql

ROOT = Path(__file__).resolve().parents[2]
EX = ROOT / "examples" / "reverse"


def _build() -> dict:
    sql = (EX / "customer_wide_features.sql").read_text()
    sources = {d["table"]: d for d in (describe.load(EX / "orders.table.json"), describe.load(EX / "customers.table.json"))}
    return recovered.build(describe.load(EX / "customer_wide.table.json"), analyze_sql(sql), sources, {}, sql_location="customer_wide_features.sql")


def test_extractor_output_is_valid_recovered_objects_and_matches_the_committed_example():
    rec = _build()
    out = recovered.check(rec)
    assert out["counts"] == {"tables": 2, "queries": 1, "feature_views": 0, "training_sets": 0, "unsupported": 0}
    assert json.loads(json.dumps(rec)) == json.loads((EX / "generated" / "recovered.json").read_text())
    assert rec["queries"][0]["imported_from"]["kind"] == "script"


def test_invalid_recovered_objects_raise_with_diagnostics():
    rec = _build()
    rec["format"] = "nope"
    with pytest.raises(featlas.FeatlasError) as e:
        recovered.check(rec)
    assert e.value.code == "RECOVERED_INVALID"
    assert any(d["path"] == "/format" for d in e.value.detail)


def test_published_schema_is_the_cores():
    assert recovered.schema() == json.loads((ROOT / "spec/fe-atlas-0.3.0/recovered-objects.schema.json").read_text())


def test_type_mapping_now_comes_from_the_core():
    assert describe.logical_type("decimal(10,0)") == "integer"
    with pytest.raises(ValueError, match="not feature types"):
        describe.logical_type("array<int>")
