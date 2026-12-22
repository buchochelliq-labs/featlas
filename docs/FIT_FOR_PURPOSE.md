# Is FE Atlas fit for Metaforge to build on?

A review done in December 2026 on branch `claude/fit-for-purpose-*`. It checks FE Atlas against
what Metaforge needs, fixes what was clearly in scope, and lists what is left and the decisions
that belong to the owner.

## The short answer

**Yes for what Metaforge needs to start, after two rounds of work in this branch.**

* **Round 1** (review): Metaforge can use FE Atlas as a Rust library (read, write back without
  loss, validation problems with a code, message and place); feature views over a persisted join
  can be written down with lineage; the Databricks adapter writes `fe.create_feature` code.
* **Round 2** (your answers to the seven questions, plus a JSON Schema): FE Atlas now has its own
  spec version, **0.3.0**, with a published JSON Schema. It adds tool-neutral build provenance,
  explicit column origins, persisted joins (with generated join SQL) and training sets (with
  leakage checks and generated `fe.create_training_set` code). 0.2.0 documents are still read.
* **Round 3** (your answers to the next questions): draft features for incomplete recovered
  features (validated loosely, refused by planning), a tool-neutral recovered-objects format for
  reverse engineering with its own JSON Schema, and the first parts of the drafter moved into the
  Rust core. Decisions recorded in the docs.
* Still open: running the generated Databricks code on a real workspace (needs credentials,
  issue #7), and porting the rest of the drafter. The 0.3.0 specification text now stands on its
  own (copied from 0.2.0 once the owner confirmed its Apache-2.0 licence).

## What a few words mean here

* **Spec**: the YAML document that describes features. FE Atlas defines its format.
* **Source**: a table features read. It can be built by a tool (for example dbt) or be a plain
  existing table.
* **Feature table (persisted join)**: Databricks feature views read only one table, so when a
  feature needs data from two tables, the join is saved into a table first (often by dbt).
* **Feature view**: a Databricks definition such as "sum of `amount` over the last 7 days per
  customer", created with `fe.create_feature`.
* **Point in time**: a feature is worked out using only what was known at a given moment, so a
  model is never trained on information from the future.
* **Training set**: rows to learn from (who, when, and the answer, called the *label*) plus the
  features of each row as of its time.
* **Leakage**: when a model sees something during training that it could not know at prediction
  time, such as the label itself or data from after the row's time.
* **JSON Schema**: a machine-readable description of the YAML format that editors and tools can
  check documents against.

## What was checked

### Tests (run locally; GitHub Actions on this account cannot run)

| Suite | Before (main) | After round 1 | After round 2 | After round 3 |
| --- | --- | --- | --- | --- |
| `cargo build --workspace` | builds | builds | builds | builds |
| `cargo test` (core, adapters, api, CLI) | 71 passed, 0 failed | 83 passed, 0 failed | 119 passed, 0 failed | 152 passed, 0 failed |
| Python `pytest tests` (after `maturin develop --release`) | 100 passed, 12 skipped, 8 errors | 109 passed, 12 skipped | 112 passed, 12 skipped, 0 errors | 116 passed, 12 skipped, 0 errors |
| Libraries on Rust 1.85.1 (core, adapters, api: build and test) | — | all pass | all pass (with `schemars`) | all pass |

The 8 errors in the first run were all in `test_local_delta_publication.py`: Spark could not
start because fetching the delta-spark package from `repos.spark-packages.org` was blocked by this
machine's network. In the second run Spark started and those 8 tests passed. They don't touch the
code changed here, so this was the environment, not the code. The 12 skipped tests need a live
Databricks workspace or optional extras; none were run and no Databricks profile was used.

### The four layers

| Layer | Can the spec express it? | Notes |
| --- | --- | --- |
| 1. Sources, incl. build lineage | **Yes** (spec 0.3.0) | Column `origin: {source, column}` links a column to a declared source; `build: {tool, project, reference, depends_on}` records how a table is built, for any tool (dbt or other). |
| 2. Persisted-join feature tables | **Yes** (spec 0.3.0) | `persisted_join: {base, relationships}`; FE Atlas writes the join `SELECT` (plain SQL, and Databricks SQL in the adapter). |
| 3. Feature views over them | **Yes** | Windowed aggregations over the feature table; the Databricks adapter maps each one exactly or says why not, and now writes `fe.create_feature` code. |
| 4. Point-in-time training and scoring | **Yes** (spec 0.3.0) | `training_sets` (spine, keys, timestamp, labels, features) with leakage checks; the Databricks adapter writes `fe.create_training_set` code. |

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

## Round 1: what was fixed (each with a test that failed before and passes now)

1. **Write a spec back from the model** (Metaforge #83, #91). New `featlas_core::emit` module.
   Test `crates/featlas-core/tests/roundtrip.rs`: every example survives YAML and JSON round trips
   unchanged; awkward strings (`yes`, `1.0`, `2026-01-01`, `a: b`, ...) are quoted correctly;
   `check_model` returns located, serialisable errors.
2. **Feature views over a persisted feature table, with lineage** (FE Atlas #8). New example
   `examples/persisted_join/` (orders built by a tool + customers table → `customer_orders` feature
   table → five 7-day features). It validates and passes 10/10 cases whose expected values were worked
   out by hand. New `featlas_core::lineage`, shown by `fe-spec explain`. Tests
   `crates/featlas-core/tests/lineage.rs` and a CLI test in `crates/featlas-cli/tests/cli.rs`.
3. **Generate `fe.create_feature` code** (FE Atlas #6). `generate` writes
   `databricks/<feature_set>/create_features.py`; features that can't be feature views are listed
   with reasons, never dropped. Tests `crates/featlas-api/tests/feature_views_code.rs` and
   `python/tests/test_feature_view_code.py` (checks the code builds exactly what the
   live-verified Python builder builds). The new code sits outside `databricks.rs`, so the
   live-run evidence pinned to that file still holds.
4. **Docs** brought in line with the code (see above).

## Round 2: your decisions, and what was built

| # | Your answer | What was built | Tests (all failed or did not compile before) |
| --- | --- | --- | --- |
| 1 | FE Atlas owns the spec; generic, no dbt in the core spec | **Spec 0.3.0** in `spec/fe-atlas-0.3.0/` (a strict superset of 0.2.0). 0.2.0 documents are still read unchanged; `fe-spec upgrade` (or `spec::upgrade` / `Project.upgrade()`) rewrites them as 0.3.0. `projects/`, the quality projects, the reverse-engineering outputs and the persisted-join example are migrated. The core and its schema mention no build tool (a test checks). | `core/tests/spec_versions.rs`, CLI `upgrade` test, `python/tests/test_training_set_code.py` |
| 2 | Generic provenance checks only, warnings | `build` provenance on sources; warnings for unknown origin sources/columns, cycles and two sources claiming one build reference (FEA-LIN-001/002, FEA-BUILD-001). The round-1 `dev.featlas:dbt` extension and its checks are gone. `build` is metadata, so it does not change identities. | `core/tests/lineage.rs` |
| 3 | Explicit origin field | `origin: {source, column}` (text still allowed for external origins); lineage and `explain` follow it. | `core/tests/lineage.rs`, CLI `explain` test |
| 4 | Optional, platform-neutral join SQL | `featlas_core::join`: validation (errors, FEA-JOIN-001) and the join `SELECT` in plain SQL; the Databricks adapter writes it with real table names (`databricks/persisted_joins/<source>.sql`). Semantics a `SELECT` cannot enforce come back as notes. No dbt model output. | `core/tests/persisted_join.rs`, `api/tests/databricks_codegen.rs`; Python runs the SQL in SQLite and gets the example's rows |
| 5 | Pin by git revision; MSRV ≤ 1.87 | `docs/guides/library.md` explains pinning by full commit SHA. Libraries build and pass on Rust 1.85.1. | Rust 1.85.1 run |
| 6 | Training sets as spec objects | `training_sets`: validation (FEA-TRAIN-001) and **leakage** (a label read by a feature directly or through column origins, FEA-TRAIN-002; a feature not read as of the row's time, FEA-TRAIN-003; a warning for a join on the current state of a versioned table). The Databricks adapter writes `databricks/training_sets/<id>.py` calling `fe.create_training_set`, or the reasons it can't. | `core/tests/training_sets.rs`, `api/tests/databricks_codegen.rs`, `python/tests/test_training_set_code.py` |
| 7 | YAML is generated for now; open an issue | Documented in the spec README and library guide; the issue is [featlas#9](https://github.com/buchochelliq-labs/featlas/issues/9). | — |
| 8 | Publish a JSON Schema matching the Rust types | `spec/fe-atlas-0.3.0/schema.json` (Draft 2020-12), linked from `docs/reference/spec.md`. The Rust model types derive `schemars::JsonSchema`; a test compares every field path of the published schema with the generated one, and another proves that comparison catches drift. Every example validates against the published schema. | `core/tests/json_schema.rs` |

### YAML comments issue

Filed by the owner as [featlas#9](https://github.com/buchochelliq-labs/featlas/issues/9)
(preserve comments and formatting when writing YAML). The spec README, library guide and CLI
reference point to it.

## Round 3: your second set of decisions, and what was built

| # | Your answer | What was done | Tests |
| --- | --- | --- | --- |
| 1 | Keep `spec_version` in the project digest | Kept, and explained in `docs/concepts/identity.md` and the spec README: an upgraded document is a different document; feature identities don't change. | `core/tests/spec_versions.rs` now also asserts the project digest changes on upgrade |
| 2 | Severities as they are | No change: provenance warnings; persisted-join and training-set problems, including leakage, errors. | existing |
| 3 | Star joins only | Spec README says chains are a later extension (persist the inner join first meanwhile). | existing |
| 4 | Training-set code only for all-Feature-Views, one label | No change; the mixed `FeatureLookup` form is a follow-up after the live check (#7), listed under "What remains". | existing |
| 5 | Reference featlas#9 | Spec README, library guide, CLI reference and this report link it. | — |
| 6 | Copy the 0.2.0 text if its licence allows | First stopped: the bundle stated no licence. **Then answered** (question 9): the 0.2.0 spec is the owner's, Apache-2.0 as part of FE Atlas. Recorded in `spec/feature-engineering-spec-v0.2.0.LICENSE.md` (next to the bundle, so the bundle and its MANIFEST stay unchanged) and in the README. **Copied**: `spec/fe-atlas-0.3.0/SPECIFICATION.md` is now self-contained: the 0.2.0 text (sections 1-13, links fixed) with an attribution note, plus the 0.3.0 rules (section 14) and versions (section 15). `SEMANTIC_RULES.md` is the 0.2.0 register plus the FEA-* rules; the 0.3.0 README is now a summary. | `core/tests/spec_bundle.rs`: the 0.2.0 bundle still matches its MANIFEST, the 0.3.0 text carries every 0.2.0 SEM rule and every FEA rule the code reports, and all links resolve |
| 7 | Allow recovered features as drafts | `draft_features` (schema and model): only `id` and `missing` are required, plus an optional partial `definition` and `imported_from`. Drafts validate loosely: an info diagnostic lists what's missing, and a warning names fields that are neither recovered nor listed. Feature sets and training sets may list a draft (warning). **Planning refuses** any deployment that publishes one (`DRAFT_FEATURE_NOT_PLANNABLE`, naming the draft and what's missing), so `generate` refuses too, and Databricks training-set code lists the draft as its reason. Drafts are a separate collection rather than a status on `features`, so the complete feature contract stays strict. | `core/tests/draft_features.rs`; `api/tests/databricks_codegen.rs` (refusal and training-set reason) |
| 8 | Drafter in Rust behind a recovered-objects format | **Format done:** `featlas.recovered/v1` (`featlas_core::recovered`), with a JSON Schema generated from the Rust types and published at `spec/fe-atlas-0.3.0/recovered-objects.schema.json`. `featlas-reverse draft --recovered` writes it (`examples/reverse/generated/recovered.json`) and the core checks it. **Drafter partly ported** (`featlas_core::drafter`): names, type mapping, the assumptions/questions report, decisions, and source drafting. `draft.py` now calls these, and regenerating the reverse example gives byte-identical output. The rest is listed below. | `core/tests/recovered.rs` (including the Rust `source()` reproducing the committed Python draft), `python/tests/test_reverse_recovered.py`, existing `test_reverse.py` |

## Review fix: empty windows on Feature Views (PR #10, review comment 5021546468)

**Finding (confirmed):** the Feature Views mapping ignored a feature's declared empty-window
value. A `count` feature declaring 0 for an empty window and one declaring -1 both mapped to
Feature Views and produced the same `fe.create_feature` code. But a Feature View returns one
value for an empty window, so one of them would silently get a value the spec does not allow,
and the training-set generator treated both as exact.

**What a Feature View returns for an empty window.** Confirmed live in platform run
42993010899 (Databricks Free Edition): `Count` returned 0; `Sum`, `Avg`, `Max` and `Last`
returned null. Each matched the spec's declared value in that run (0 mismatches, with an
empty-window entity). **Not confirmed** (no workspace here): `Min` and `First` over an empty
window (very likely null, but never observed), and Azure Databricks (#7).

**Fix:** only those observed pairs map to Feature Views: `Count` with empty value 0, and
`Sum`/`Avg`/`Max`/`Last` with empty null. Everything else falls back to the Unity Catalog feature
table with a reason that names the declared and the actual empty value: any other declared
value, an `error` policy, and `Min`/`First` (not observed). Because `create_features.py` and the
training-set code are generated from the same filtered mapping, a training set over such a
feature gets no code and says why. The check lives in `databricks_fv_code.rs`, so the
live-pinned `databricks.rs` is unchanged.

**Tests** (the first failed before the fix): `api/tests/feature_views_code.rs`
`feature_views_only_for_empty_window_behaviour_proven_live` (a count with empty value -1, and a
`min`, fall back to the feature table; `create_features.py` drops to 4 calls; the training set
gets reasons, not code) and `empty_window_policy_table` (each operator and policy).

## Review fix: label leakage through column origins (PR #10, review comment 5021546445)

**Finding (confirmed):** the leakage check compared feature inputs only with the spine's own
label columns. When a label column's `origin` pointed upstream (the label is a copy of another
column), a feature reading that upstream column, or another copy of it, passed.

**Fix:** each label is expanded through its column origins, transitively, and a feature input
leaks when its own origins meet that set. Covered: a feature reading the label directly, reading
the column the label was copied from, or reading a sibling copy that shares the label's origin.
Other label comparisons were checked and need no change: label versus key/timestamp compares
columns of the spine table itself, and the Databricks generator's label check is about column
names. The spec text now says that an `origin` object means "copied from": a label computed from
a column (for example future spend from order amounts) should have a text origin, or the check
will rightly flag every feature on that column.

**Tests** (the first two failed before the fix): `core/tests/training_sets.rs`
`a_feature_reading_the_column_a_label_comes_from_is_leakage`,
`a_feature_reading_a_sibling_copy_of_a_labels_origin_is_leakage`,
`a_label_from_an_unrelated_column_is_not_leakage`; the existing direct and through-persisted-table
tests still pass.

## Spec refinement ("for everyone's sanity")

A review of the 0.3.0 spec listed 13 improvements. Done (all optional, additive). PR #10 was merged
before these commits reached it, so they are carried on the follow-up branch with offset windows:

| Item | What changed | Tests |
| --- | --- | --- |
| Copy versus computed origins | `origin: {source, column, derivation: copy \| computed}`. Lineage follows both; leakage follows only copies; persisted joins may only copy. | `training_sets.rs`, `persisted_join.rs` |
| Lifecycle and tags | `lifecycle {status: active \| deprecated \| retired, replaced_by, since, note}` and `tags` on features, feature sets, training sets. Deprecated in use: warning naming the replacement; retired in use: error (FEA-LIFE-001). Metadata, not identity. | `lifecycle.rs` |
| Profiles | Named shared defaults (`profiles`, `profile`) for any collection; expanded on read, compacted on write; identities unchanged (FEA-PROF-001). On the example, sources and features shrink about 30% (lists such as columns and inputs stay per object). | `profiles.rs` |
| Primer | `spec/fe-atlas-0.3.0/PRIMER.md`: a non-normative, plain-language tour with excerpts from the example. | link check in `spec_bundle.rs` |

Also done, on the next branch (after PR #10): **offset windows**, `window.offset_seconds`
(spec 14.7). The local evaluator computes them, history must cover lookback plus offset, and
the Databricks adapter refuses them at planning (`core.window_offset` unsupported) until they
are lowered and run live. Tests: `core/tests/offset_windows.rs` (a sum shifted back one day,
expected values worked out by hand; the history rule; identities unchanged when the offset is 0; a
negative offset rejected) and `api/tests/databricks_codegen.rs`
(`databricks_refuses_offset_windows_until_they_are_lowered`).

Not done yet (bigger semantic changes, for separate decisions): calendar windows;
more aggregations (standard deviation, variance, percentiles) and types (decimal, arrays for
embeddings); one label concept shared by consumers and training sets; deriving feature lineage
instead of declaring it; multi-file projects (shared source catalogs); row-level steps and chains
in persisted joins; request-time and streaming inputs; training-set splits; folding section 14
into the main text with one rule numbering, and resolvable schema URLs.

## Reverse engineering readiness

The owner's later constraint: FE Atlas (and Metaforge through it) must eventually turn existing
work into the spec: feature tables and feature views in a workspace, the feature definitions
logged with models, and Python/SQL scripts and notebooks (`fe.create_feature`, `FeatureLookup`,
`create_training_set`, plain SQL joins and aggregations). Nothing was built for that yet; the spec
was checked so nothing blocks it.

### What the spec now allows (built in this round, with tests)

* **Only recoverable things are required.** `build` needs only `tool` (may be `unknown`);
  `reference` and `depends_on` are optional. A training set may have no labels (scoring spines,
  unknown label) and even no timestamp: that is a warning (`TRAINING_SPINE_NO_TIMESTAMP`, leakage
  risk) and no platform code is generated, but the recovered object can be recorded. Origins
  that can't be resolved stay text (`unknown` is fine).
* **Where an object came from.** Sources, entities, relationships, features, feature sets and
  training sets may carry `imported_from: {kind, location, detail?, tool?, confidence,
  imported_at?}`, with `confidence` one of `high`, `medium`, `low`, `unknown`. It is metadata:
  it never changes identities (tested).
* Tests: `crates/featlas-core/tests/reverse_readiness.rs` and a Databricks test for training sets
  without a label or timestamp (`crates/featlas-api/tests/databricks_codegen.rs`). Both failed
  before.

Still required by the 0.2.0 base, which importers must fill with their best value or `unknown`:
names, descriptions and owners, every source column's lineage entry, source time columns
(event and availability time), retention, and each feature's full contract (window, missingness,
history, quality). These are what make a feature exact. An importer that cannot recover them
should say so in its report and use `imported_from.confidence: low`, rather than the spec
silently guessing. Making them optional would let invalid features through; that is a decision
for you (question 7).

### How `featlas_reverse` (Python) fits the new shapes

| Need | Today | Needed for 0.3.0 |
| --- | --- | --- |
| Spec version | Drafts 0.3.0 (changed in this branch); drafts validate | — |
| SQL that builds a wide feature table | Yes: aggregates, filters, windows, CTEs, recency, lookups, derived ratios (sqlglot, Databricks dialect) | — |
| Joins in the SQL | Become relationships plus joins inside each feature | When the target is Feature Views: emit a `persisted_join` source and features over it |
| Column origins | Text `"<table>.<column>"` | `{source, column}` when the table is a declared source |
| Build provenance | Not recorded | Fill `build` from a build tool's manifest or job definition when given |
| Import provenance | Assumptions and questions in a separate report | Also set `imported_from` (legacy table, SQL file and statement, confidence from the report) |
| `fe.create_feature`, `Feature(...)`, `FeatureLookup`, `create_training_set` in Python | Not read | Parse Python (AST) and notebooks; map to features, feature sets and training sets |
| Feature definitions logged with models | Not read | Read the model's stored feature spec; map to a training set and its features |
| Workspace objects (feature tables, feature views) | Reads table descriptions only (`describe.from_spark`) | List feature tables, keys, timeseries columns and feature views (read-only) |
| Several scripts or statements | One query per run | Many files, cross-file lineage |

### Should it move to Rust?

Agreed with the owner, and started in round 3 (format defined, drafter partly ported).
Recommendation: **split it, rather than move it all.**

* Move the **drafting** (turning recovered facts into spec objects, the decisions and the
  assumptions/questions report) into the Rust core, behind a tool-neutral "recovered objects"
  JSON format. Metaforge then gets drafting through the same library and API it already uses,
  with one implementation of the rules.
* Keep the **extractors** pluggable and allowed in Python: SQL analysis relies on sqlglot, which
  has no equal in Rust today (`sqlparser-rs` covers less of the Databricks dialect), and reading
  Python code, notebooks and models is easiest in Python. Extractors emit the recovered-objects
  JSON; a Rust extractor can replace one later without changing the drafter.
* Workspace reading needs credentials and belongs in an adapter (outside the core), not in the
  library Metaforge links.

### Suggested follow-up issues (not opened)

1. **Finish the Rust drafter** (format already defined): port the rest of `draft_spec` to
   `featlas_core::drafter` so it drafts a whole project from `featlas.recovered/v1`: population
   and availability decisions, dimension joins to relationships, features from query outputs
   (aggregate, recency, lookup, expression, per-output windows and filters), feature set,
   consumer, acceptance suite and deployment. Then `draft.py` becomes a thin caller.
2. **Drafter: persisted joins and origin objects**: emit `persisted_join` sources and
   `{source, column}` origins when targeting Feature Views; fill `imported_from`.
3. **Extractor: Python feature code and notebooks**: `fe.create_feature`, `Feature(...)`,
   `FeatureLookup`, `create_training_set` (AST), Databricks notebook source and `.ipynb`.
4. **Extractor: features logged with models**: read a logged model's feature spec into a
   training set.
5. **Extractor: workspace inventory (Databricks adapter, read-only)**: feature tables, keys,
   timeseries columns, feature views (`fe.list_features`), with lineage; Metaforge #87.
6. **Extractor: build-tool manifests**: fill `build` from a build tool's project files (for
   example a dbt manifest), as an adapter or extension, never core.
7. **Round-trip tests for importers**: generated code → re-imported spec → same identities.

## What remains

* **#7, live acceptance on Azure Databricks**: not attempted (needs credentials). None of the
  generated Databricks code from this branch (`create_features.py`, persisted-join SQL, training
  sets) has run on a real workspace; the next live run should call all three.
* **#6 acceptance as written**: "the fault-count example generates feature views". It can't: in
  that example events become visible after their event time, which feature views cannot
  represent, so the adapter correctly keeps those features on the feature table and says why. The
  persisted-join example is the one that maps.
* **Training sets beyond Feature Views**: code is generated only when every feature is a Feature
  View and there is one label (owner decision). The mixed form with `FeatureLookup` for features
  that stay on a feature table is a **follow-up after the live check (#7)**.
* **Drafter port**: the orchestration of `draft_spec` is still Python (see follow-up 1 below);
  the drafter does not yet read recovered `feature_views` or `training_sets` (no extractor writes
  them yet).
* **0.2.0 normative text**: not copied into an FE Atlas document until its licence is known
  (question 9). The core does not compute training-set values itself (no local evaluator for a
  whole training set yet); each feature is already tested by its own cases.
* **Persisted joins**: only joins from the base table (a star), not chains (owner decision; chains
  are a later extension). The `SELECT` doesn't
  check "more than one match", unmatched-row errors or the joined table's availability time; those
  come back as notes.
* **Reading a workspace (#87), publishing behind approvals (#88)**: outside FE Atlas; it never
  deploys. `featlas_reverse` (#89) exists in Python only and drafts 0.3.0 documents.
* **Other platforms (#90)**: the core has no Databricks or tool code; Feast exists as a second
  adapter.

## Questions answered so far

Round 1's seven questions and round 2's eight were all answered (see the round 2 and round 3
tables), and question 9 (the 0.2.0 licence: the owner's, Apache-2.0) is answered and acted on.

## Open questions for you (the owner)

None at the moment.

Question 10 (example rows on drafts) was answered **yes**: drafts now carry recovered `examples`
(inputs plus the existing system's output). They are checked loosely (warnings for bad times,
undeclared sources, or columns that don't match a source) and never executed while the feature
is a draft. `drafts::complete_draft` (also `complete_draft` in the API) replaces the draft with
its completed feature and turns the examples into an acceptance suite `<draft>_recovered`. Tests:
`core/tests/draft_features.rs` (a real feature turned back into a draft with its own case's rows
as examples validates; completing it gives a suite that passes; bad rows are warnings with paths)
and `api/tests/databricks_codegen.rs` (`complete_draft` through the API).
