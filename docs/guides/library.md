# Using FE Atlas as a Rust library

Another Rust program (for example Metaforge) can depend on the core directly instead of calling
the CLI. The crates are not on crates.io (`publish = false`), so depend on them by git revision:

```toml
[dependencies]
featlas-core = { git = "https://github.com/buchochelliq-labs/featlas", rev = "<commit>" }
# Optional: the JSON API used by the CLI, MCP server and Python (pulls in the adapters).
featlas-api = { git = "https://github.com/buchochelliq-labs/featlas", rev = "<commit>" }
```

Rust ≥ 1.85 is enough for `featlas-core`, `featlas-adapters` and `featlas-api` (checked with
Rust 1.85.1). Only the `fe-spec` CLI needs 1.90.

## Read, write and validate

```rust
use featlas_core::{emit, load, parse::Format};

let (loaded, report) = load::load_project(bytes, Format::Yaml);
for d in &report.diagnostics {
    // d.code, d.severity, d.stage, d.rule, d.path (JSON pointer), d.location (line/column), d.message
}
let project = loaded.expect("valid").project;     // typed model: featlas_core::model::Project

let yaml = emit::to_yaml(&project);               // or emit::to_json
let report = emit::check_model(&project);         // validate an in-memory model
```

* `emit::to_yaml` / `to_json` write a document that reads back to an equal `Project` with the
  same logical identities (tested for every example). Comments and hand formatting are not kept.
* Diagnostic `path`s are JSON pointers into the model (`/features/0/entity`), so an editor can
  point at its own object; `location` is the line/column in the text that was validated.
* `lineage::feature_lineage(&project, "feature.id")` gives the sources a feature reads and,
  through persisted joins, the original sources and their dbt models.

The core does no network I/O and has no vendor code; `load::load_path` is the only function that
reads a file.
