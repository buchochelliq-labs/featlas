# Using FE Atlas as a Rust library

Another Rust program (for example Metaforge) can depend on the core directly instead of calling
the CLI.

## Pin a git revision

The crates are not published to crates.io (`publish = false`). Depend on them by **git
revision**, never by branch, so a build always gets the same FE Atlas code:

```toml
[dependencies]
featlas-core = { git = "https://github.com/buchochelliq-labs/featlas", rev = "<full commit sha>" }
# Optional: the JSON API used by the CLI, MCP server and Python (pulls in the adapters).
featlas-api = { git = "https://github.com/buchochelliq-labs/featlas", rev = "<full commit sha>" }
```

* Use the full 40-character commit SHA. Cargo records it in `Cargo.lock`; commit the lockfile.
* All FE Atlas crates you use must name the **same** `rev`, or Cargo builds two copies.
* To upgrade, change the `rev`, run `cargo update -p featlas-core` (and `-p featlas-api`), and
  re-run your tests. Read `docs/FIT_FOR_PURPOSE.md` and `spec/fe-atlas-0.3.0/README.md` for
  spec changes between revisions.
* `featlas_core::spec::CURRENT` is the spec version the revision writes;
  `featlas_core::spec::SUPPORTED` the versions it reads.

**Rust version:** `featlas-core`, `featlas-adapters` and `featlas-api` build and pass their tests
on Rust 1.85 (the workspace's `rust-version`), so any consumer on Rust ≥ 1.85, such as 1.87,
can use them. Only the `fe-spec` CLI needs 1.90. FE Atlas keeps the library MSRV at or below 1.87.

## Read, write and validate

```rust
use featlas_core::{emit, load, parse::Format, spec};

let (loaded, report) = load::load_project(bytes, Format::Yaml);
for d in &report.diagnostics {
    // d.code, d.severity, d.stage, d.rule, d.path (JSON pointer), d.location (line/column), d.message
}
let mut project = loaded.expect("valid").project;  // featlas_core::model::Project
spec::upgrade(&mut project);                       // 0.2.0 -> 0.3.0 (no-op on 0.3.0)

let yaml = emit::to_yaml(&project);                // or emit::to_json
let report = emit::check_model(&project);          // validate an in-memory model
```

* `emit::to_yaml` / `to_json` write a document that reads back to an equal `Project` with the
  same logical identities (tested for every example).
* Treat written YAML as **generated**: comments and hand formatting are not kept. Keeping hand
  edits is tracked in [featlas#9](https://github.com/buchochelliq-labs/featlas/issues/9).
* Diagnostic `path`s are JSON pointers into the model (`/training_sets/0/spine/labels/0`), so an
  editor can point at its own object; `location` is the line/column in the text validated.
* The JSON Schema of the document is `spec/fe-atlas-0.3.0/schema.json`; the model types derive
  `schemars::JsonSchema` if you want to generate your own (for example TypeScript types).

## Lineage, persisted joins and training sets (spec 0.3.0)

* `lineage::feature_lineage(&project, "feature.id")`: the sources a feature reads and, through
  column origins, persisted joins and `build.depends_on`, the original sources.
* `join::plain_join_sql(&project, "source_id")`: the `SELECT` that builds a persisted-join
  source, in plain SQL with logical names, plus notes on what the SELECT does not enforce.
  `join::join_select` takes your own table/column naming and quoting.
* `training::training_diagnostics(&project)`: training-set checks, including label leakage
  (also part of normal validation).

`featlas_api::snowflake_code` writes [Snowflake Feature Store code](snowflake.md) in memory.

The core does no network I/O and has no vendor or tool-specific code; `load::load_path` is the
only function that reads a file.
