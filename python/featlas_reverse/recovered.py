"""Recovered objects (``featlas.recovered/v1``): what this extractor found, in the tool-neutral
JSON the Rust core's drafter reads.

``build(target, analysis, sources, decisions)`` packages a SQL analysis with the table
descriptions it read and the decisions a person supplied. ``check(recovered)`` validates it with
the core (format tag, JSON Schema, types). The schema is published at
``spec/fe-atlas-0.3.0/recovered-objects.schema.json``.
"""

from __future__ import annotations

import json
from typing import Any

from . import describe
from .analyze import Analysis

FORMAT = "featlas.recovered/v1"
EXTRACTOR = {"name": "featlas_reverse.sql", "version": "0.1.0"}


def _table(desc: dict, imported_from: dict | None) -> dict:
    d = describe.load(dict(desc))
    if imported_from:
        d["imported_from"] = imported_from
    return d


def build(target: dict, analysis: Analysis, sources: dict[str, dict], decisions: dict | None = None,
          sql_location: str | None = None) -> dict:
    """Recovered objects for one feature table built by one SQL query."""
    q = analysis.to_dict()
    unsupported = q.pop("unsupported")
    q["unsupported"] = unsupported
    q["imported_from"] = {"kind": "script", "location": sql_location or "unknown", "tool": EXTRACTOR["name"],
                          "confidence": "low" if unsupported else "medium"}
    out: dict[str, Any] = {
        "format": FORMAT,
        "extractor": dict(EXTRACTOR),
        "target": _table(target, {"kind": "feature_table", "location": target["table"], "confidence": "high"}),
        "tables": [_table(d, {"kind": "table", "location": d["table"], "confidence": "high"}) for d in sources.values()],
        "queries": [q],
        "unsupported": unsupported,
    }
    if decisions:
        out["decisions"] = decisions
    return out


def check(recovered: dict) -> dict:
    """Validate with the core; raises ``featlas.FeatlasError`` with diagnostics when invalid."""
    from featlas import _call, _native

    return _call(_native.recovered_check, json.dumps(recovered))


def schema() -> dict:
    from featlas import _native

    return json.loads(_native.recovered_schema())
