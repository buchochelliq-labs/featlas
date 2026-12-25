# Reverse engineering existing feature tables

**In plain terms:** most teams already have feature tables built by SQL that nobody fully
remembers. `featlas_reverse` reads that SQL and the table descriptions, writes a featlas spec for
the same features, and lists every guess it had to make so a person can confirm it. It can then
cut a very wide table into several smaller ones, regenerate them from the spec, and produce a
read-only SQL query that proves the new tables give the same numbers as the old one — or shows
exactly where the old table was wrong (for example, it counted data that arrived too late).

```mermaid
flowchart LR
  L[(legacy table<br/>+ its SQL)] --> A[analyze<br/>SQL → candidate features]
  D[table descriptions<br/>columns, keys, tags] --> R
  A --> R[draft<br/>spec + report of<br/>assumptions & questions]
  H{{human / agent<br/>answers questions}} --> R
  S[(source sample<br/>+ legacy outputs)] --> C[characterize<br/>legacy outputs as goldens]
  C --> R
  R --> V[spec.yaml<br/>validates, fixtures pass]
  V --> SP[split-analyze<br/>strategies + metrics]
  SP --> DEC{{decision record}} --> AP[split-apply<br/>one table per group]
  AP --> G[fe-spec generate<br/>Spark SQL]
  G --> P[parity SQL<br/>legacy vs regenerated]
```

## Who uses which part

| You are… | Read |
| --- | --- |
| A data/ML engineer porting a table | [Drafting a spec](drafting.md), [Characterization tests](characterization.md) |
| Deciding how to split a 100-column table | [Splitting wide tables](splitting.md) |
| A platform engineer rebuilding tables | [Regeneration and parity](regenerate.md), [Databricks guide](../guides/databricks.md) |
| A reviewer | [Worked example](example.md) — every artifact is checked in — and the evidence below |
| An agent / tool integrator | [Reference](reference.md): CLI, MCP tools, skills |

## Ground rules (from the code and skills)

* **Read-only.** The CLI and MCP tools take inline documents and return results; they never read
  from or write to a warehouse or catalog (`python/featlas_reverse/mcp_server.py` docstring).
  Running generated or parity SQL is the caller's job, with its own authorized connection.
* **Nothing is guessed silently.** SQL outside the supported shape goes to `unsupported`; every
  default the drafter takes is an `assumption`; gaps it cannot fill are `questions`
  (`draft.py` docstring).
* **No re-implemented semantics.** The core (through the `featlas` bindings) validates, tests and
  generates (`featlas_reverse/__init__.py`).
* **Acceptance cases are never invented.** The drafter emits structural cases and, when given
  samples, characterization cases whose goldens are the legacy table's own outputs.
* **The legacy table is never modified.** The regenerated table defaults to
  `<legacy>_featlas`; cutover is a human decision (skills `featlas-reverse-engineer`,
  `featlas-regenerate`).
* Drafts carry `metadata.status: draft` until a human has reviewed the assumptions.

## Evidence

| Test | What it proves |
| --- | --- |
| `python/tests/test_reverse.py::test_draft_reproduces_legacy_outputs` | The legacy SQL runs unchanged on local Spark over synthetic sources; the drafted spec, with characterization cases from the legacy outputs, passes all fixtures in the core; every aggregate has a legacy-golden case |
| `…::test_split_by_domain_regenerates_legacy_values` | `tag:domain` is ranked first with 6 groups; every split table is regenerated through the generated Spark SQL; regenerated values equal the legacy table column by column; the generated parity SQL reports 3 rows compared, 0 missing, 0 mismatches |
| `…::test_late_arrival_is_a_reported_legacy_divergence` | An order that arrived after `as_of` is counted by the legacy SQL but not by the spec; the difference surfaces as characterization failures for that tenant only |
| `…::test_draft_with_windows_recency_and_lookups_reproduces_legacy_outputs` | Legacy SQL with chained CTEs, 7- and 14-day columns inside a 30-day `WHERE`, recency (`TIMESTAMPDIFF`) and lookups (`MAX_BY`/`MIN_BY`): the drafted spec passes its legacy-golden cases in the core, and the tables regenerated through the Databricks lowering on local Spark equal the legacy outputs column by column |
| `…::test_analyzer_reports_constructs_without_an_exact_spec_form` | `DATEDIFF`, `TIMESTAMPDIFF(MINUTE, …)`, windows ending before `as_of` and `MAX_BY` over an expression are reported unsupported with the reason, never approximated |
| `…::test_draft_with_joins_becomes_relationships_and_reproduces_legacy` | A LEFT JOIN to a dimension and an INNER valid-time JOIN to a policy history become relationships (`none` and `as_of`); a tenant-less dimension under a tenant-scoped entity is reported (SEM-ENT-002); the drafted spec passes legacy-golden cases and the Databricks lowering on local Spark equals the legacy outputs |
| `…::test_one_query_compares_the_legacy_table_with_a_draft_before_anything_is_built` | The comparison query over the unbuilt draft, whole and split: 0 differences against the legacy rows, and exactly the planted ones when a value is changed or a row removed |
| `…::test_joins_drafted_as_one_table_reproduce_legacy_outputs` | A LEFT and a valid-time INNER join drafted as one persisted table: every feature reads that table only, and the comparison query finds 0 differences against the legacy rows |
| `python/tests/test_reverse_mcp.py::test_agent_workflow_over_mcp` | The MCP server end to end: draft → split analyze → split apply → parity SQL → generate, all inline; invalid input returns `isError` |

CI runs `test_reverse_mcp.py` in the `python-bindings` job and `test_reverse.py` in the
`spark-differential` job (`.github/workflows/ci.yml`). All four tests passed when run locally
while writing these pages (not recorded under `docs/evidence/`).
