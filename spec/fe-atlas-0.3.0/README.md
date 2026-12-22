# FE Atlas Feature Engineering Specification 0.3.0

From 0.3.0 FE Atlas owns the feature engineering specification. 0.3.0 is the vendored
[Feature Engineering Specification 0.2.0](../feature-engineering-spec-v0.2.0/) plus a few
optional, tool-neutral additions. Everything 0.2.0 says still holds; this page lists only what
0.3.0 adds.

* **Schema:** [`schema.json`](schema.json) (JSON Schema Draft 2020-12, `$id`
  `https://github.com/buchochelliq-labs/featlas/spec/fe-atlas-0.3.0/schema.json`). It is
  self-contained, embedded in `featlas-core`, and checked by tests against the Rust model types
  (same field names) and against every example.
* **Normative text:** 0.2.0's [SPECIFICATION.md](../feature-engineering-spec-v0.2.0/SPECIFICATION.md)
  and semantic rules, plus the rules below (`FEA-*`).

## What 0.3.0 adds

All additions are optional. A 0.2.0 document becomes a valid 0.3.0 document by changing
`spec_version` from `0.2.0` to `0.3.0`; nothing else.

### Column origins (`sources[].lineage.upstream_columns[].origin`)

`origin` is either text (an external origin, as in 0.2.0) or an object naming a column of a
declared source:

```yaml
upstream_columns:
- column: customer_segment
  origin: {source: customers, column: segment}
  description: Joined from customers on customer_id.
```

**FEA-LIN-001** (warning): an origin object names a declared source and one of its columns.
**FEA-LIN-002** (warning): a source is not built from itself, directly or transitively (through
origins, persisted joins or build dependencies).

### Build provenance (`sources[].build`)

How the table behind a source is built, in tool-neutral terms. Metadata only: it never changes
how features are computed.

```yaml
build:
  tool: example-builder              # any builder: a transformation tool, a scheduler, ...
  project: shop                      # optional
  reference: models/customer_orders
  depends_on: [models/stg_orders]
```

Only `tool` is required (it may be `unknown`); `project`, `reference` and `depends_on` are
optional, because reverse engineering cannot always recover them. A `depends_on` entry equal to
another source's `build.reference` (same `tool`) links the two sources; other entries are external references, kept as text. **FEA-BUILD-001** (warning): one
`tool`/`project`/`reference` identifies one source. Tool-specific meaning belongs in an adapter or
an extension, never in the core spec.

### Persisted joins (`sources[].persisted_join`)

Feature views read one table, so a join is persisted into a table first and features are defined
on that table. The persisted table is a source that says how it is built from declared sources:

```yaml
persisted_join:
  base: orders                       # row grain; the left side of every join
  relationships: [order_customer]    # declared relationships from the base
```

**FEA-JOIN-001** (errors): the base and relationships are declared; every relationship starts at
the base; no source is joined twice or to itself; every column of the persisted source has an
origin object in the base or a joined source, of the same type; a column taken from a
left-joined source is nullable.

Only **star joins from the base** are supported: every relationship starts at the base source.
Chains (orders → customers → regions) are a later extension; until then, persist the inner join
first as its own source and join that.

The relationship's `join_type`, `unmatched` and `temporal` give the join semantics. FE Atlas can
write the `SELECT` that builds the table (`featlas_core::join`; Databricks SQL from the
Databricks adapter); semantics a `SELECT` cannot enforce (for example `multiple_matches: error`)
are returned as notes.

### Training sets (`training_sets`)

A spine of labelled rows and the features evaluated as of each row's timestamp:

```yaml
training_sets:
- id: churn_training
  version: 1.0.0
  name: Churn training set
  description: Churn labels with the order features as of each prediction time.
  owner: example.ml
  entity: customer
  spine:
    source: churn_labels
    entity_keys: [{entity_key: customer_id, column: customer_id}]
    timestamp_column: prediction_at
    labels: [churned]
  features:
  - {feature: customer.order_count_7d, version: 1.0.0}
```

`labels` may be empty (a scoring spine, or a recovered training set whose label is unknown).
`timestamp_column` is optional only so that a recovered training set without one can be recorded;
it is then flagged (warning) as not point in time, and no platform code is generated for it.

Point-in-time meaning: for each spine row, every feature takes the value the spec defines at
`as_of` = the row's `timestamp_column` (the same as-of semantics as any feature: only source data
available at that instant).

* **FEA-TRAIN-001** (errors): the entity, spine source and spine columns exist; each entity key
  is bound once, with the key's type; the timestamp column is a timestamp; labels are not keys
  or the timestamp; features are declared, at that version, for that entity, listed once.
* **FEA-TRAIN-002** (error, leakage): a label is never a feature. No feature (or feature it
  depends on) reads a label column, directly or through column origins of persisted tables.
* **FEA-TRAIN-003** (error, leakage): no feature sees data after the row's timestamp: each uses
  the `as_of` availability cutoff and source-as-known reconstruction. A warning when a feature
  reads a persisted join that joins the current rows of a versioned source without an `as_of`
  relationship (its values may come from after the row's time).

### Import provenance (`imported_from`)

Sources, entities, relationships, features, feature sets and training sets may say where reverse
engineering imported them from. Tool-neutral metadata: it never changes meaning or identity.

```yaml
imported_from:
  kind: feature_view               # table, feature_table, feature_view, model, script, notebook, ...
  location: main.features.order_count_7d
  detail: create_feature call in notebooks/features.py, cell 3   # optional
  tool: example-importer                                     # optional
  confidence: medium               # high | medium | low | unknown
  imported_at: '2026-12-01T00:00:00Z'                        # optional
```

### Draft features (`draft_features`)

A recovered feature whose contract is not complete yet. Only `id` and `missing` (a non-empty list
of what is still needed) are required; `version`, `name`, `description`, `entity`, a partial
`definition` (any subset of a feature's fields) and `imported_from` are optional.

```yaml
draft_features:
- id: customer.mean_order_amount_7d
  entity: customer
  missing: [time.window, missingness, quality, history, acceptance]
  definition: {transform: {kind: aggregate, operation: mean}}
```

**FEA-DRAFT-001**: drafts validate loosely (an info diagnostic lists what is missing; a warning
names feature fields that are neither recovered nor listed). Feature sets and training sets may
list a draft (warning). Planning refuses any deployment that publishes a draft
(`DRAFT_FEATURE_NOT_PLANNABLE`), so nothing is evaluated or generated until the draft is completed
and moved to `features`. Drafts are kept apart from `features` so the complete feature contract
stays strict.

### Recovered objects (`recovered-objects.schema.json`)

Not part of a spec document: the tool-neutral JSON (`featlas.recovered/v1`) that
reverse-engineering extractors write and the drafter in `featlas-core` reads: tables, queries,
feature views, training sets, decisions and unsupported constructs, each with optional
`imported_from`. Schema: [`recovered-objects.schema.json`](recovered-objects.schema.json),
generated from the Rust types.

### Designed to be filled by reverse engineering

Every 0.3.0 addition is optional, and inside them only what an importer can always recover is
required: `build.tool`, `imported_from.kind/location/confidence`, a training set's spine source
and entity keys. Unknown text values (an origin, an owner, a description) may be written as
`unknown`. Origins an importer cannot resolve to a declared column stay text.

## Reading 0.2.0 documents and upgrading

* `featlas` reads both 0.2.0 and 0.3.0. A 0.2.0 document is validated against the 0.2.0 schema
  and keeps `spec_version: 0.2.0`, so its identities are unchanged. Using a 0.3.0 field in a
  document that says 0.2.0 is a schema error.
* Upgrade a file with `fe-spec upgrade old.yaml --out new.yaml` (or `featlas_core::spec::upgrade`
  and `featlas_core::emit::to_yaml`, or `Project.upgrade()` in Python). Feature, source,
  feature-set and consumer identities do not change; the project-level digest does, because it
  includes `spec_version`. That is deliberate: an upgraded document is a different document (it
  is read against a different schema and may use 0.3.0 fields), so its project identity changes,
  while the meaning of each feature, and so its identity, does not.
* Any other `spec_version` is rejected (`SPEC_VERSION_UNSUPPORTED`).

## Generated YAML

Documents written by tools (`emit::to_yaml`, `fe-spec upgrade`, Metaforge) are treated as
generated: comments and hand formatting are not kept when a document is written again. Editing
generated YAML by hand and keeping comments is tracked in [featlas#9](https://github.com/buchochelliq-labs/featlas/issues/9).
