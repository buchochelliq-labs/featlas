# Is FE Atlas fit for Metaforge to build on?

A review done in December 2026 on branch `claude/fit-for-purpose-*`. It checks FE Atlas against
what Metaforge needs, fixes what was clearly in scope, and lists what is left and the decisions
that belong to the owner.

## The short answer

**Mostly yes, with three gaps closed in this branch and a few decisions left for you.**

* Metaforge can now use FE Atlas as a Rust library: read a spec, write one back without losing
  anything, and get validation problems with a code, a message and the exact place they apply.
* The production shape (dbt sources → persisted-join feature table → feature views → point-in-time
  training) can be written down, validated and tested, and lineage is traced back through every
  step. There is a worked example.
* The Databricks adapter now writes the `fe.create_feature` code for feature views, not just a
  description of them.
* Still open: running that new code on a real workspace (needs credentials, issue #7), generated
  training-set code, and a few design choices listed at the end.

## What a few words mean here

* **Spec**: the YAML document that describes features. FE Atlas defines its format.
* **Source**: a table features read. It can be built by dbt or be a plain existing table.
* **Feature table (persisted join)**: Databricks feature views read only one table, so when a
  feature needs data from two tables, the join is saved into a table first (often by dbt).
* **Feature view**: a Databricks definition such as "sum of `amount` over the last 7 days per
  customer", created with `fe.create_feature`.
* **Point in time**: a feature is worked out using only what was known at a given moment, so a
  model is never trained on information from the future.

## What was checked

### Tests (run locally; GitHub Actions on this account cannot run)

| Suite | Before (main) | After (this branch) |
| --- | --- | --- |
| `cargo build --workspace` | builds | builds |
| `cargo test` (core, adapters, api, CLI) | 71 passed, 0 failed | 83 passed, 0 failed (12 new) |
| Python `pytest tests` (after `maturin develop --release`) | 100 passed, 12 skipped, 8 errors | 109 passed, 12 skipped, 0 errors (1 new test) |
| Libraries on Rust 1.85.1 (core, adapters, api: build and test) | — | build, all tests pass |

The 8 errors in the first run were all in `test_local_delta_publication.py`: Spark could not
start because fetching the delta-spark package from `repos.spark-packages.org` was blocked by this
machine's network. In the second run Spark started and those 8 tests passed. They don't touch the
code changed here, so this was the environment, not the code. The 12 skipped tests need a live
Databricks workspace or optional extras; none were run and no Databricks profile was used.

### The four layers

| Layer | Can the spec express it? | Notes |
| --- | --- | --- |
| 1. Sources, incl. dbt lineage | **Yes** (after this branch) | Column lineage already existed as text. Now an origin like `orders.amount` that names a declared source is followed as a real link, and dbt provenance is recorded in the `dev.featlas:dbt` extension (metadata only). |
| 2. Persisted-join feature tables | **Yes**, as a source built from other sources | FE Atlas describes the persisted table and its lineage; it does not itself generate the dbt/SQL that builds the join (see questions). |
| 3. Feature views over them | **Yes** | Windowed aggregations over the feature table; the Databricks adapter maps each one exactly or says why not, and now writes `fe.create_feature` code. |
| 4. Point-in-time training and scoring | **Yes in the core** | Consumers read features as of each row's time; labels look forward and are only built once their window is complete. Generated `fe.create_training_set` code does not exist yet (Metaforge #85). |

### The core as a library for Metaforge

| Need | Before | After |
| --- | --- | --- |
| Stable, public types | Yes: `featlas_core::model::Project` and friends, serialisable | Same. Not semver-stable yet (version 0.1.0, not published). |
| Validation with structured errors and locations | Yes: `load::load_project` returns diagnostics with code, severity, stage, rule, JSON-pointer path and line/column | Same, plus `emit::check_model` to validate a model held in memory |
| Write the spec back without loss | **No writer existed** | `emit::to_yaml` / `to_json`; every example reads back to an equal model with equal identity hashes |
| No I/O or Databricks in core | Yes (only `load_path` reads a file; no network, no vendor code) | Same |
| Rust version documented | Documented as 1.85 for libraries, 1.90 for the CLI; Metaforge #83 assumed 1.90 was needed | Checked: libraries build and pass on 1.85.1, so Metaforge (on 1.87) does **not** need to upgrade to use the core. New guide: `docs/guides/library.md` |

### Docs against the code

README, `docs/status.md`, the Databricks guide and the runbook still said feature views were
"not implemented", while the code maps them and a live run verified the values. Fixed.

## What was fixed (each with a test that failed before and passes now)

1. **Write a spec back from the model** (Metaforge #83, #91). New `featlas_core::emit` module.
   Test `crates/featlas-core/tests/roundtrip.rs`: every example survives YAML and JSON round trips
   unchanged; awkward strings (`yes`, `1.0`, `2026-01-01`, `a: b`, ...) are quoted correctly;
   `check_model` returns located, serialisable errors.
2. **Feature views over a persisted feature table, with lineage** (FE Atlas #8). New example
   `examples/persisted_join/` (orders from dbt + customers table → `customer_orders` feature table
   → five 7-day features). It validates and passes 10/10 cases whose expected values were worked
   out by hand. New `featlas_core::lineage`, shown by `fe-spec explain`. Tests
   `crates/featlas-core/tests/lineage.rs` and a CLI test in `crates/featlas-cli/tests/cli.rs`.
3. **Generate `fe.create_feature` code** (FE Atlas #6). `generate` writes
   `databricks/<feature_set>/create_features.py`; features that can't be feature views are listed
   with reasons, never dropped. Tests `crates/featlas-api/tests/feature_views_code.rs` and
   `python/tests/test_feature_view_code.py` (checks the code builds exactly what the
   live-verified Python builder builds). The new code sits outside `databricks.rs`, so the
   live-run evidence pinned to that file still holds.
4. **Docs** brought in line with the code (see above).

## What remains

* **#7, live acceptance on Azure Databricks**: not attempted (needs credentials). The new
  `create_features.py` has also never run on a real workspace; the next live run should call it.
* **#6 acceptance as written**: "the fault-count example generates feature views". It can't: in
  that example events become visible after their event time, which feature views cannot
  represent, so the adapter correctly keeps those features on the feature table and says why. The
  new persisted-join example is the one that maps.
* **Training-set code** (Metaforge #85): no generated `fe.create_training_set(...)` or plain
  point-in-time SQL for a training spine yet.
* **Checks for Metaforge #86**: most already exist as validation rules (missing time columns,
  duplicate ids, type mismatches, availability after the as-of time). A "label time before
  feature time" check across a training set does not exist yet, because training sets are not a
  spec object.
* **Reading a workspace (#87), publishing behind approvals (#88)**: outside FE Atlas today; FE
  Atlas never deploys. `featlas_reverse` (#89) exists in Python only, not in the Rust API.
* **Other platforms (#90)**: the core has no Databricks code; Feast exists as a second adapter.
* **Comments and layout** are not kept when Metaforge rewrites a hand-edited spec.

## Questions for you (the owner)

1. **Who owns the spec text?** It is stored as "vendored unchanged" Feature Engineering
   Specification 0.2.0. If FE Atlas is now its owner, should we start an FE Atlas-versioned spec
   (say 0.3.0) and make things like dbt provenance and persisted joins first-class fields instead
   of an extension and a naming convention?
2. **dbt provenance**: is `dev.featlas:dbt` (`model`, `project`, `unique_id`, `depends_on`) the
   right shape? Should problems with it stay warnings, or become errors?
3. **Lineage convention**: an origin `"<source id>.<column>"` naming a declared source is treated
   as a link. Is that acceptable, or do you want an explicit field (spec change)?
4. **Should FE Atlas build the persisted join?** Today the join table is described, not
   generated; it is assumed to be built by dbt or similar. Alternatively the spec could describe
   the join and FE Atlas could generate the SQL or dbt model.
5. **Publishing the crates**: depend by git revision (as documented), or publish to crates.io
   with a stability promise?
6. **Training sets**: should a training set (spine + features + label) become a spec object, so
   FE Atlas generates `fe.create_training_set` and checks label leakage, or stay in Metaforge?
7. **Editable YAML** (Metaforge #91): if people edit generated YAML by hand, their comments are
   lost on the next write. Is the YAML read-only, or does it need comment-preserving edits?
