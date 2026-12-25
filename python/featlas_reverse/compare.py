"""One read-only query comparing a legacy table with what a drafted spec computes.

``parity.parity_sql`` compares tables that were already built. ``comparison_sql`` needs nothing
built: it folds the generated SQL (the same statements a build runs) into one ``SELECT`` and
compares its result with the legacy rows of one ``as_of``. Use it to settle a draft, before
anything is created.

It uses no session settings. The generated SQL works in UTC with ANSI arithmetic, so run it in a
session with both (a Databricks SQL warehouse has both unless someone changed them).
"""

from __future__ import annotations

import json
import re

import yaml

import featlas

from .parity import mapping_from_project, parity_sql

_INSTANT = re.compile(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d{1,6})?Z")


# Text, comments and quoted names, which stay as they are, or a parameter (not a ``::`` cast).
_SKIP_OR_PARAMETER = r"'(?:[^'\\]|\\.)*'|--[^\n]*|/\*.*?\*/|`[^`]*`|(?<![:\w]):(?P<parameter>[A-Za-z_]\w*)"


def _fill(sql: str, parameters: dict[str, str], views: dict[str, str], tables: dict[str, str]) -> str:
    """Put values in for parameters, and other names or a ``SELECT`` in for views and tables, in one
    pass that leaves text and comments alone."""
    parts = [rf"FROM (?P<table>{'|'.join(map(re.escape, tables))})(?!\.)"] if tables else []
    parts.append(_SKIP_OR_PARAMETER)
    if views:
        parts.append(rf"(?<!\w)(?P<view>{'|'.join(map(re.escape, sorted(views, key=len, reverse=True)))})(?!\w)")

    def put(m: re.Match) -> str:
        found = m.groupdict()
        if found.get("table"):
            return f"FROM (\n{tables[found['table']]}\n)"
        if found.get("view"):
            return views[found["view"]]
        if found["parameter"]:
            if found["parameter"] not in parameters:
                raise ValueError(f"The generated SQL needs {found['parameter']}, which one query cannot supply")
            return parameters[found["parameter"]]
        return m.group()

    return re.sub("|".join(parts), put, sql, flags=re.DOTALL)


def comparison_sql(project: dict, legacy_table: str, legacy_as_of_column: str, keys: list[str], as_of: str, deployment: str | None = None) -> dict:
    """``{"sql", "columns"}``: one row with ``rows_compared``, ``missing_in_legacy``,
    ``missing_in_new`` and ``mismatched_<column>`` per column (see ``parity``)."""
    if not _INSTANT.fullmatch(as_of):
        raise ValueError("as_of must be a UTC instant such as 2026-06-01T00:00:00Z")
    from .draft import to_yaml

    dep = project["deployments"][0]["id"] if deployment is None else deployment
    generated = featlas.Project(to_yaml(project)).generate(dep)
    parameters = {"as_of": f"TIMESTAMP '{as_of}'", "publication_sequence": "NULL", "publication_id": "NULL", "materialization_id": "NULL"}
    # A table the spec builds from a join isn't there yet: read its SELECT instead.
    unbuilt = {}
    joins = json.loads(generated["files"].get("databricks/persisted_joins.json", '{"joins": []}'))["joins"]
    bindings = {b["source"]: b["location"] for d in project["deployments"] if d["id"] == dep for b in d["source_bindings"]}
    for j in joins:
        if not j.get("file"):
            raise ValueError(f"No SQL for the joined table {j['source']}: {'; '.join(j['reasons'])}")
        loc = bindings[j["source"]]
        unbuilt[".".join(f"`{x}`" for x in [*loc["namespace"], loc["name"]])] = _fill(generated["files"][j["file"]].strip().rstrip(";"), parameters, {}, {})

    ctes: dict[str, str] = {}
    snapshots: dict[str, str] = {}
    artifacts = list(generated["artifacts"].items())
    for n, (_, art) in enumerate(artifacts):
        steps = [*art["bind_sources"], *art["stages"], *(f["computed"] for f in art["features"]), art["snapshot"]]
        # Two feature sets may name a view alike and define it differently.
        own = {s["view"]: s["view"] if len(artifacts) == 1 else f"s{n}_{s['view']}" for s in steps}
        for s in steps:
            ctes[own[s["view"]]] = _fill(s["sql"].strip().rstrip(";"), parameters, own, unbuilt)
        snapshots[art["output_table"].replace("`", "")] = own[art["snapshot"]["view"]]

    mapping = {c: {"table": snapshots[m["table"]], "column": m["column"]} for c, m in mapping_from_project(project, dep).items()}
    tolerance = {f["id"].split(".", 1)[1]: f["output"]["numeric_tolerance"] for f in project["features"] if f["output"]["type"] == "number" and f["output"].get("numeric_tolerance")}
    compared = parity_sql(legacy_table, legacy_as_of_column, keys, mapping, as_of, tolerance)
    head, body = compared.split("\nWITH ", 1)
    assert head.startswith("--")
    note = f"-- {legacy_table} compared with the drafted definitions at {as_of}. Reads only; nothing is built.\n"
    sql = note + "WITH " + ",\n".join(f"{name} AS (\n{text}\n)" for name, text in ctes.items()) + ",\n" + body
    return {"sql": sql, "columns": list(mapping)}


def load_document(text: str) -> dict:
    """A spec as YAML or JSON. JSON is read as JSON: YAML would take a number such as 1e-9 for text."""
    try:
        return json.loads(text)
    except ValueError:
        return yaml.safe_load(text)


def t_comparison(a: dict) -> dict:
    return comparison_sql(load_document(a["document"]), a["legacy_table"], a["legacy_as_of_column"], a["keys"], a["as_of"], a.get("deployment"))
