# FE Atlas Feature Engineering Specification 0.3.0

From 0.3.0 FE Atlas owns the feature engineering specification. 0.3.0 is the vendored
[Feature Engineering Specification 0.2.0](../feature-engineering-spec-v0.2.0/) plus a few
optional, tool-neutral additions. Everything 0.2.0 says still holds.

* **New here?** Start with the plain-language [PRIMER.md](PRIMER.md) (non-normative).
* **Schema:** [`schema.json`](schema.json) (JSON Schema Draft 2020-12, `$id`
  `https://github.com/buchochelliq-labs/featlas/spec/fe-atlas-0.3.0/schema.json`). It is
  self-contained, embedded in `featlas-core`, and checked by tests against the Rust model types
  (same field names) and against every example.
* **Normative text:** [SPECIFICATION.md](SPECIFICATION.md), self-contained: the 0.2.0 text
  (sections 1-13) plus the 0.3.0 rules (section 14) and versions (section 15). Rule register:
  [SEMANTIC_RULES.md](SEMANTIC_RULES.md).
* **Licence:** Apache-2.0 as part of FE Atlas; derived from the Feature Engineering Specification
  0.2.0 ([licence note](../feature-engineering-spec-v0.2.0.LICENSE.md)).

## What 0.3.0 adds (summary; the normative text is SPECIFICATION.md sections 14-15)

* Column origins `origin: {source, column, derivation?}` (copy or computed; text still allowed): 14.1.
* Build provenance `build: {tool, project?, reference?, depends_on?}`: 14.2.
* Persisted joins `persisted_join: {base, relationships}`, star joins only: 14.3.
* Training sets `training_sets`, with leakage checks: 14.4.
* Lifecycle and tags (`active`, `deprecated`, `retired`, `replaced_by`): 14.5.
* Profiles: named shared defaults objects inherit, so documents state only what differs: 14.6.
* Offset windows `window.offset_seconds` ("the week before last"): 14.7.
* Import provenance `imported_from`: 14.8.
* Draft features `draft_features`, with unverified example rows that become test cases when
  completed: 14.9.
* Recovered objects for reverse engineering
  ([`recovered-objects.schema.json`](recovered-objects.schema.json)): 14.10.
* Every addition is optional and fillable by reverse engineering: 14.11.
* Reading 0.2.0, `fe-spec upgrade`, the project digest, and generated YAML
  ([featlas#9](https://github.com/buchochelliq-labs/featlas/issues/9)): 15.
