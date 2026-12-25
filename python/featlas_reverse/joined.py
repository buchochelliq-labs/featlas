"""Move the joins inside features into one persisted table (``persisted_join``).

Some targets compute a feature from one table only (Databricks Feature Views, for one). SQL that
joins is drafted with the joins inside each feature; ``persist_joins`` declares the joined rows as
a table of their own instead, and points the features at it. The core writes that table's
``SELECT`` (``databricks/persisted_joins/<source>.sql``) and says what a ``SELECT`` cannot enforce.

The features compute the same values from the same rows, with one difference, which is reported: a
joined table is read as it is when the persisted table is built, as the legacy job read it, not as
it was known at each ``as_of``.
"""

from __future__ import annotations

import copy
from typing import Any

from .draft import _cols_at


def _repoint(e: Any, alias: str, moved: dict[tuple[str, str], str]) -> Any:
    """Columns of joined tables become columns of the one table, under its alias."""
    if isinstance(e, list):
        return [_repoint(x, alias, moved) for x in e]
    if not isinstance(e, dict):
        return e
    out = {k: _repoint(v, alias, moved) for k, v in e.items()}
    if isinstance(out.get("input"), str) and isinstance(out.get("column"), str):
        name = moved.get((out["input"], out["column"]))
        if name:
            out.update(input=alias, column=name)
    return out


def persist_joins(project: dict, table: str | None = None, id: str | None = None) -> dict:
    """Return ``{"project", "table", "columns", "assumptions"}``; ``table`` is null when nothing joins.

    ``table``: ``catalog.schema.name`` for the joined rows (default: ``<fact table>_joined`` beside
    the regenerated feature table). ``id``: the new source's id (default: ``<fact source>_joined``).
    """
    p = copy.deepcopy(project)
    joining = [f for f in p["features"] if f["transform"].get("joins")]
    if not joining:
        return {"project": p, "table": None, "columns": {}, "assumptions": []}
    sources = {s["id"]: s for s in p["sources"]}
    rels = {r["id"]: r for r in p["relationships"]}
    in_use = {j["relationship"] for f in joining for j in f["transform"]["joins"]}
    used = [r for r in rels if r in in_use]
    bases = {rels[r]["from"]["source"] for r in used}
    if len(bases) != 1:
        raise ValueError(f"The joins start from several tables ({', '.join(sorted(bases))}); only one can be the base")
    fact = sources[bases.pop()]
    sid = id or f"{fact['id']}_joined"
    if id in sources:
        raise ValueError(f"decisions.joins.id: there is already a source {id}")
    while sid in sources:
        sid += "_rows"

    # Every column the features read, each under one name. The base table's keep theirs.
    names: dict[tuple[str, str], str] = {(fact["id"], c["name"]): c["name"] for c in fact["columns"]}
    taken = {c["name"].lower() for c in fact["columns"]}
    source_of: dict[str, dict[str, str]] = {}
    for f in joining:
        t = f["transform"]
        source_of[f["id"]] = {i["alias"]: i["source"] for i in f["inputs"]}
        for a, s in source_of[f["id"]].items():
            if s == fact["id"]:
                continue
            for c in sorted(_cols_at([t.get("value"), t.get("filter"), t.get("order_by"), t.get("distinct_by")], a)):
                if (s, c) in names:
                    continue
                name = c if c.lower() not in taken else f"{s}_{c}"
                n = 2
                while name.lower() in taken:
                    name, n = f"{s}_{c}_{n}", n + 1
                names[(s, c)] = name
                taken.add(name.lower())

    def column(s: str, c: str, name: str) -> dict:
        col = copy.deepcopy(next(x for x in sources[s]["columns"] if x["name"] == c))
        left = any(rels[r]["to"]["source"] == s and rels[r]["unmatched"] == "preserve_null" for r in used)
        return {**col, "name": name, "nullable": col["nullable"] or left}

    joined_ids = [rels[r]["to"]["source"] for r in used]
    says = f"Rows of {fact['name']} joined with {', '.join(sources[x]['name'] for x in joined_ids)}"
    table_source = {
        **copy.deepcopy(fact),
        "id": sid, "name": sid.replace("_", " ").capitalize(),
        "description": f"{says}, kept as one table because the features read columns of more than one.",
        "columns": [column(s, c, name) for (s, c), name in names.items()],
        "lineage": {
            "description": f"{says}.", "code": None,
            "upstream_columns": [{"column": name, "origin": {"source": s, "column": c}, "description": f"Copied from {sources[s]['name']}."} for (s, c), name in names.items()],
        },
        "persisted_join": {"base": fact["id"], "relationships": used},
    }
    for k in ("build", "imported_from"):
        table_source.pop(k, None)
    p["sources"].append(table_source)

    for f in joining:
        t, of = f["transform"], source_of[f["id"]]
        moved = {(a, c): names[(s, c)] for a, s in of.items() for (s2, c) in names if s2 == s}
        alias = sid
        cols = {c for i in f["inputs"] if i["source"] == fact["id"] for c in i["columns"]}
        for k in ("value", "filter", "order_by", "distinct_by", "group_by"):
            if t.get(k):
                for a, s in of.items():
                    cols |= {names[(s, c)] for c in _cols_at(t[k], a)}
                t[k] = _repoint(t[k], alias, moved)
        t.update(input=alias, joins=[])
        f["inputs"] = [{"alias": alias, "source": sid, "columns": sorted(cols)}]
        lineage = []
        for x in f["lineage"]["sources"]:
            if "population" in x["roles"] or x["source"] not in of.values():
                lineage.append(x)
                continue
            # The joined tables' own keys and times were used by the join, which is done by now.
            roles = [r for r in x["roles"] if r != "join_key" and (x["source"] == fact["id"] or r in ("value", "filter", "ordering"))]
            if roles:
                lineage.append({**x, "source": sid, "column": names[(x["source"], x["column"])], "roles": roles})
        f["lineage"]["sources"] = lineage

    # A feature built on a moved one reads the joined table through it, so its cases need that too.
    moved_ids = {f["id"] for f in joining}
    while more := {f["id"] for f in p["features"] if f["id"] not in moved_ids and any(d["feature"] in moved_ids for d in f["dependencies"])}:
        moved_ids |= more
    dropped = 0
    for suite in p["acceptance_suites"]:
        kept = []
        for case in suite["cases"]:
            if case["feature"]["id"] in moved_ids:
                if case["source_rows"].get(fact["id"]):
                    continue  # Its rows are of the tables before the join; the core doesn't run the join.
                case["source_rows"][sid] = []
                status = next(s for s in case["context"]["source_status"] if s["source"] == fact["id"])
                case["context"]["source_status"].append({**status, "source": sid})
            kept.append(case)
        dropped += len(suite["cases"]) - len(kept)
        suite["cases"] = kept
    out = {"project": p, "table": None, "columns": {name: {"source": s, "column": c} for (s, c), name in names.items()}, "assumptions": []}
    for d in p["deployments"]:
        bound = next(b for b in d["source_bindings"] if b["source"] == fact["id"])
        ns = d["output_targets"][0]["location"]["namespace"]
        fq = table or ".".join([*ns, f"{bound['location']['name']}_joined"])
        parts = fq.split(".")
        d["source_bindings"].append({
            **copy.deepcopy(bound), "source": sid,
            "location": {**bound["location"], "namespace": parts[:-1], "name": parts[-1]},
            "column_mapping": {name: name for name in names.values()},
        })
        d["access"]["required_permissions"].append({"resource": sid, "privilege": "read"})
        out["table"] = fq
    out["assumptions"].append({
        "decision": "joins.as", "value": "table",
        "why": f"The joined rows are kept in {out['table'] or sid}. It reads {', '.join(sources[x]['name'] for x in joined_ids)} as they are when it is built, as the legacy job did.",
    })
    if dropped:
        out["assumptions"].append({"decision": "samples", "value": "omitted", "why": f"{dropped} characterization case(s) hold rows from before the join, so they were left out."})
    return out
