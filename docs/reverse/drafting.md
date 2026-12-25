# Drafting a spec from a legacy table

**In plain terms:** you give featlas the SQL that builds the old table and a short JSON
description of each table involved. It works out the entity (for example "customer"), the time
window, the filters and each column's calculation, and writes a spec. Things it cannot know for
sure — which table lists all customers, which column says when a row arrived — become
*assumptions* (it picked a default) or *questions* (it needs you). You answer and run it again.

## Inputs

### The SQL

`python/featlas_reverse/analyze.py` parses one `SELECT` with sqlglot (Databricks dialect). The
supported shape is the usual batch feature table:

```sql
SELECT <entity keys>, [<as_of>,] <aggregate or expression> AS <feature>, ...
FROM <fact table> [alias] [JOIN <dimension> ON <equi-join>]
WHERE <event time> >= <anchor> - INTERVAL n <unit> AND <event time> < <anchor> [AND <filters>]
GROUP BY <entity keys>
```

* Aggregates: `COUNT(*)`, `COUNT(x)`, `COUNT(DISTINCT x)`, `SUM`, `AVG`, `MIN`, `MAX`.
* Filters per column: `FILTER (WHERE c)`, `CASE WHEN c THEN x END`, or shared `WHERE` conjuncts.
* **Per-column windows.** A window bound inside a column's filter —
  `COUNT(*) FILTER (WHERE ts >= :as_of - INTERVAL 7 DAYS)` or
  `SUM(CASE WHEN ts >= :as_of - INTERVAL 14 DAYS THEN x END)` — becomes that feature's own
  `time.window`, intersected with the shared `WHERE` window (rows must pass both: the narrower
  lower bound wins; a wider one is noted). The bound must be on the same event-time column.
  A bound that ends before `as_of` (`ts < :as_of - INTERVAL 7 DAYS`) has no spec form: windows
  end at `as_of`; it is reported unsupported.
* **Recency.** `TIMESTAMPDIFF(SECOND, MAX(ts), :as_of)` becomes `kind: recency` (unit `second`,
  rounding `floor`, output `integer` with minimum 0, empty window → `null`); a filter on the
  `MAX` (`FILTER`/`CASE`) becomes the recency filter. `unix_timestamp(:as_of) -
  unix_timestamp(MAX(ts))` and the `CAST(... AS BIGINT)` form are accepted with a recorded
  assumption: they floor each side before subtracting, so they equal the spec only when event
  times are whole seconds. `ts` must be the window's event-time column.
  `DATEDIFF` (calendar-day boundaries) and `TIMESTAMPDIFF` in other units are unsupported: no
  spec form reproduces them exactly.
* **Lookups.** `MAX_BY(value, ts)` / `MIN_BY(value, ts)` become `kind: lookup` with
  `order_by: [{column: ts, direction: desc|asc}]` and `on_tie: error`. The report records that
  legacy `MAX_BY` skips rows whose ordering value is null and picks an arbitrary row on ties,
  where the spec rejects both (`NULL_ORDER_KEY`, `LOOKUP_TIE`); the two agree when the ordering
  column is non-null and unique per entity in the window.
* **CTEs.** A CTE of the form `SELECT <columns, expressions or *> FROM <table> [WHERE ...]` is
  inlined: the reference becomes the table (keeping the outer alias), the CTE's `WHERE` joins the
  outer `WHERE` (the `ON` clause for a joined CTE), and `expr AS name` projections replace outer
  references to `name`. Chains of such CTEs resolve in order. A CTE with `GROUP BY`, joins,
  `DISTINCT`, `LIMIT`, window functions, set operations, or recursion stays and is reported
  unsupported with the reason.
* **Joins.** Each `[LEFT] JOIN dim ON fact.k = dim.k [AND ...]` becomes a spec relationship
  `<fact>_to_<dim>` (`many_to_one`, `join_type` left/inner, null keys never match, unmatched rows
  kept with nulls for LEFT and dropped for INNER, multiple matches fail). Adding
  `AND fact.ts >= dim.valid_from AND (dim.valid_to IS NULL OR fact.ts < dim.valid_to)` makes it a
  valid-time (`as_of`) relationship probed at the fact event time; without it the relationship is
  `temporal: none` and the report records that the legacy job read the dimension as it was when
  the job ran, while the spec reads only rows available at `as_of`. A feature joins a dimension
  when it reads one of its columns; an INNER join filters rows, so every feature joins it. The
  dimension's key must make the join many-to-one (else an assumption is recorded: the spec fails a
  run on multiple matches where SQL would duplicate fact rows). Under a tenant-scoped entity a
  join must pair the tenant key (SEM-ENT-002); a tenant-less dimension is reported unsupported
  with the advice to scope it by tenant or declare the entity single-tenant
  (`decisions.entity.tenant_key = null`). Chains (dimension joined to dimension), other `ON`
  predicates and FULL/RIGHT joins are unsupported.
* **Joins as one table.** Feature Views read one table, so a feature that joins can't become one.
  With `decisions.joins = {"as": "table"}` the joined rows are drafted as a table of their own (a
  source with `persisted_join`, named `<fact>_joined`, or `decisions.joins.table`) and the
  features that joined read it (`joined.py`). The values are the same, except that the joined
  tables are read as they are when that table is built, as the legacy job read them; the report
  says so. Characterization cases of those features are left out, since the core doesn't run the
  join; [`comparison_sql`](regenerate.md#compare-a-draft-before-building-anything) checks them.
* Derived outputs that combine other outputs (`a / b`, `a / NULLIF(b, 0)`, `COALESCE(...)`)
  become expression features with dependencies; a derived feature's window is the widest of its
  inputs'. A derived output over an output that could not be translated is reported too.
* Interval units `SECOND`, `MINUTE`, `HOUR`, `DAY`, `WEEK` become elapsed seconds.
* Anything else (other non-equi join conditions, `HAVING`, window functions, UDFs…) is returned in
  `unsupported` with its SQL fragment. The skill tells the agent to translate each by hand
  (relationships, a learned/custom contract) or drop it with a reason — never leave a legacy
  column silently unmapped.

`featlas-reverse analyze <sql>` prints what was understood without drafting.

### Table descriptions (`featlas.table-description/v1`)

One JSON per table (`python/featlas_reverse/describe.py`):

```json
{"table": "main.sales.orders", "comment": "...", "owner": "sales-data",
 "primary_key": ["order_id"], "timeseries_key": null,
 "tags": {"domain": "sales"},
 "columns": [{"name": "order_id", "type": "string", "nullable": false,
              "comment": "...", "tags": {"domain": "sales", "business_unit": "retail"}}]}
```

Types are Spark SQL names, mapped to logical types by `describe.logical_type` (integral types and
`decimal(p,0)` → `integer`; other decimals, `double`, `float` → `number`; `string`/`varchar`/
`char` → `string`; `boolean`; `timestamp*`; `date`). On Databricks,
`describe.from_spark(spark, "cat.sch.tbl")` builds a description read-only from `DESCRIBE TABLE`,
`SHOW TBLPROPERTIES`, `SHOW CREATE TABLE` and `information_schema.column_tags`. Column **tags**
(`domain`, `business_unit`, `owner`, `classification`, `unit`) are what the
[split analysis](splitting.md) uses.

## Drafting

```sh
featlas-reverse draft --table wide.table.json --sql wide.sql \
  --source orders.table.json --source customers.table.json \
  [--decisions decisions.json] --out spec.yaml --report drafting-report.json
```

`draft.draft_spec` builds the project and a **report** with four parts:

| Part | Meaning |
| --- | --- |
| `assumptions` | Each default taken: `decision` (dotted key), `value`, `why` |
| `questions` | Each gap: `decision`, `question`, `options`, `blocking` |
| `unsupported` | SQL the analyzer did not translate |
| `mapping` | Every legacy column → feature id, version and the legacy SQL |

A blocking question stops the draft (no spec is written; the CLI exits 2). Otherwise the spec is
written and validated with the core; the CLI prints a one-line summary and exits 1 if validation
fails.

### What is decided, and how

| Decision | Default rule (`draft.py`) | Blocking if missing? |
| --- | --- | --- |
| `entity.keys` | the `GROUP BY` columns | yes (no `GROUP BY`) |
| `entity.id` | most specific key without `_id` | — |
| `entity.tenant_key` | a key matching `tenant`/`org`/`account` (null = single-tenant) | — |
| `window` / `window.lookback` | the `WHERE` window | yes (no window, or no lower bound) |
| `population.table` | a provided table whose primary key equals the entity keys, preferring registry-like names (`customers`, `accounts`, `dim_`…) | yes if none — "The fact table cannot be the population: it has many rows per entity." |
| `population.event_time` | a column like `registered_at`, `created_at`, `signup_ts`… | — |
| `sources.<table>.available_time` | a column like `available_at`, `ingested_at`, `_loaded_at`, `_commit_timestamp`… | no: falls back to the event time with the assumption "No availability column: rows assumed visible at their event time (NOT point-in-time safe)" and a non-blocking question |
| `missingness.empty` (derived) | `0` for `count`, `count_distinct` and `COALESCE(SUM(...), 0)`; otherwise `null` (derived expressions: `null`) | — (the core warns `EMPTY_IDENTITY_REVIEW` for a sum/mean/min/max empty value) |
| `earliest_as_of` | `2026-01-01T00:00:00Z`, also used as the sources' `earliest_reproducible_at` | — |
| `target.table` | `<legacy>_featlas`, next to the legacy table | — |
| `samples` | none | no: a non-blocking question asks for characterization samples |

Answers go in `decisions` (a JSON object, `--decisions` on the CLI). The keys the drafter reads
(`draft.py`):

| Key | Example |
| --- | --- |
| `population.table`, `population.event_time` | `{"population": {"table": "main.crm.customers"}}` |
| `sources[<fully qualified table>].available_time` / `.primary_key` | `{"sources": {"main.sales.orders": {"available_time": "ingested_at"}}}` |
| `project.id`, `project.owner`, `entity.id`, `entity.tenant_key`, `feature_set.id`, `target.table`, `deployment.id`, `deployment.environment`, `earliest_as_of` | nested objects following the dotted key, e.g. `{"entity": {"tenant_key": null}}` |
| `samples` | characterization samples ([next page](characterization.md)) |
| `joins.as`, `joins.table`, `joins.id` | `{"joins": {"as": "table"}}`: one persisted joined table (default `relationships`: joins inside each feature) |
| `structural_as_of` | `as_of` of the structural cases (default `2026-06-01T00:00:00Z`) |

`missingness.empty` is derived from the SQL and is not a decision key: review the
`EMPTY_IDENTITY_REVIEW` warnings and edit the spec if "no rows" does not mean 0 for the business.

!!! warning "Availability time is the assumption that matters most"
    If no ingestion/availability column exists, the spec — like the legacy code — is not
    point-in-time safe: late rows leak into history and replay is not reproducible. The skill
    asks the agent to say so prominently and look for an ingestion timestamp (`_ingested_at`,
    CDF `_commit_timestamp`, a landing-zone column).

### What the spec contains

For each output column: a feature with the declared input columns, the window, availability
cutoff `as_of` (inclusive), the transform (filters combined with `and`), output type, missingness,
lineage roles, `history` with `earliest_as_of`, and a structural acceptance case (empty population
→ no rows). Sources get `quality.completeness.mode: external_status` ("an empty table proves no
coverage"). The deployment binds the legacy source tables read-only and targets the new table.
YAML is written in the restricted profile: no anchors, strings quoted where YAML 1.1 would retype
them (`draft.py::to_yaml`).

See the [worked example](example.md) for real report entries and an excerpt of the drafted spec.
