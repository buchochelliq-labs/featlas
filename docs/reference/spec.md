# Specification versions and JSON Schema

| Version | Owner | Schema | Read by featlas | Written by featlas |
| --- | --- | --- | --- | --- |
| **0.3.0** | FE Atlas | [`spec/fe-atlas-0.3.0/schema.json`](https://github.com/buchochelliq-labs/featlas/blob/main/spec/fe-atlas-0.3.0/schema.json) | yes | yes (current) |
| 0.2.0 | vendored Feature Engineering Specification | [`spec/feature-engineering-spec-v0.2.0/schemas/`](https://github.com/buchochelliq-labs/featlas/tree/main/spec/feature-engineering-spec-v0.2.0/schemas) | yes | only when a 0.2.0 document is written back unchanged |

New to the spec? Read the plain-language primer first:
[`spec/fe-atlas-0.3.0/PRIMER.md`](https://github.com/buchochelliq-labs/featlas/blob/main/spec/fe-atlas-0.3.0/PRIMER.md).

The 0.3.0 specification stands on its own:
[`spec/fe-atlas-0.3.0/SPECIFICATION.md`](https://github.com/buchochelliq-labs/featlas/blob/main/spec/fe-atlas-0.3.0/SPECIFICATION.md)
(the 0.2.0 text plus the 0.3.0 rules in section 14 and versions in section 15) and its rule
register [`SEMANTIC_RULES.md`](https://github.com/buchochelliq-labs/featlas/blob/main/spec/fe-atlas-0.3.0/SEMANTIC_RULES.md).
Both specifications are the FE Atlas owner's work under Apache-2.0
([licence note](https://github.com/buchochelliq-labs/featlas/blob/main/spec/feature-engineering-spec-v0.2.0.LICENSE.md)).

* The schema is JSON Schema Draft 2020-12 and self-contained. Editors can use it for completion
  and structure checks; semantic checks (references, types, time, leakage) still need `featlas`.
* `crates/featlas-core/tests/json_schema.rs` checks that it names exactly the fields of the Rust
  model types (`featlas_core::model`, which derive `schemars::JsonSchema`) and that every example
  validates against it.
* Upgrade: `fe-spec upgrade old.yaml --out new.yaml`.
* Reverse engineering: extractors write recovered objects (`featlas.recovered/v1`), schema
  [`spec/fe-atlas-0.3.0/recovered-objects.schema.json`](https://github.com/buchochelliq-labs/featlas/blob/main/spec/fe-atlas-0.3.0/recovered-objects.schema.json),
  generated from `featlas_core::recovered` (a test checks the published file).
