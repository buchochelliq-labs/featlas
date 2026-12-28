# Status and roadmap

**In plain terms:** this is the single page that says what works today, what has been proven
where, and what is not built yet. Other pages describe current behaviour and link here instead
of repeating status claims. If you change what featlas can do, update this page (and the records
it cites).

Statements are taken from `README.md`, `docs/EVIDENCE.md`, `docs/DECISIONS.md`, the code and
the tests they cite. Counts are those recorded in the evidence files unless a row says
otherwise; building this site does not re-measure them.

## Current state

| Area | State | Evidence |
| --- | --- | --- |
| Canonical core, fixtures, negatives | Done. 50/50 reference cases of the vendored examples pass; 3 adapter-only cases (example 04) are `not_executed`, never passes. | [EVIDENCE.md](EVIDENCE.md), `docs/evidence/fixtures-*.json` |
| Quality policies `error` / `warn` / `quarantine` | Done in the core and in generated Spark SQL ([Quality policies](concepts/quality.md), DECISIONS D12). | `projects/quality/*.yaml`; local Spark differential (quality projects + `test_quarantine_reports_the_violating_rows_and_warn_keeps_values`) |
| Label datasets | Done in the core (`fe-spec label`) and lowered to Spark (`core.label_construction`, `featlas_databricks.labels.LabelRun`) ([Labels](concepts/labels.md)). | `projects/labels/spend_training_dataset.json` goldens; `crates/featlas-core/tests/labels.rs`; `test_generated_label_sql_matches_goldens_and_core` |
| Databricks code generation | Done; differential-tested on local Apache Spark 4.0.1 (46 reference cases recorded in `docs/evidence/local-spark-differential.json`; the suite now also covers the quality projects and label cases). | `python/tests/test_local_spark_differential.py` |
| Live Databricks acceptance | **Passed on Databricks Free Edition (AWS, serverless).** Run 42984352013 on the current adapter sources: differential 60/60 and Unity Catalog publication 8/8 (same scope as runs 42847828392 and 42816483568). Earlier run 42771706619: 49/49 and 7/7. Platform job (scheduled job, online store, Feature Views): pending. **Azure Databricks: not run.** | [run 42984352013](evidence/databricks-live/run-42984352013/RUN.md), [run 42907049080](evidence/databricks-live/run-42907049080/RUN.md), [run 42890653921](evidence/databricks-live/run-42890653921/RUN.md), [run 42847828392](evidence/databricks-live/run-42847828392/RUN.md), [run 42771706619](evidence/databricks-live/RUN.md) |
| Databricks capability reports | Lock-driven ([Capabilities](concepts/capabilities.md#the-databricks-adapter-lock)). For this commit the compute, source-read, publication, replay and label-construction checks are `supported_native` with `live_target` evidence from run 42984352013, which tested the current adapter sources (`databricks.rs`, `runner.py`, `cli.py`, `online.py`, `feature_views.py`); `core.scheduling` and the online-store checks are `unverified` until the platform job passes, so `execution_ready: false`. | `crates/featlas-adapters/src/databricks_lock.json`, `docs/evidence/capability-report-databricks.json` |
| Publication protocol on local Delta Lake | Exercised (one MERGE per publication, commit-instant evidence, idempotent retry, identity conflict, crash recovery, table identity). Unity Catalog constraints, three-part names and in-commit timestamps are not exercised locally. | [EVIDENCE.md](EVIDENCE.md) |
| Reverse engineering (`featlas_reverse`) | Done: SQL analysis (simple CTEs, per-column windows, recency, lookups), drafting with an assumptions report, characterization goldens, wide-table split, parity SQL, MCP server, three agent skills ([Reverse engineering](reverse/index.md)). | `python/tests/test_reverse.py` (local Spark), `python/tests/test_reverse_mcp.py` |
| Storage rebinding | Boundary proof with an in-memory test double (example 06); not a second production store and not a migration. | `crates/featlas-adapters/tests/rebinding.rs` |
| Online serving on Databricks | Generated and tested locally ([Stores](guides/stores.md), D15). Live on Free Edition: staging, Online Feature Store creation and `publish_table` succeeded; the FeatureSpec needs `CREATE FUNCTION` on `featlas.synthetic_features` (not granted), so online visibility has not been observed and the online checks stay `unverified`. | `tests/test_local_online_staging.py`, [platform run 42993010899](evidence/databricks-live/platform-run-42993010899/RUN.md) |
| Feature Views | Per-feature exact mapping or reasons (`feature_api: feature_views`, D16). **Verified live** in platform run 42993010899: the mapped features equal featlas' values on Databricks Free Edition (0 mismatches, empty window and null latest value included). | [platform run 42993010899](evidence/databricks-live/platform-run-42993010899/RUN.md), `tests/test_scheduling.py::test_feature_views_mapping_is_exact_or_falls_back_with_reasons` |
| Feast store | `dev.featlas:feast`: offline and online publication with observed visibility; point-in-time reads equal the core consumer API; replay unsupported, online atomicity unverified (D17). | `tests/test_local_feast.py` (Feast 0.67.0, local) |
| Snowflake Feature Store code | Written by `snowflake_code` for the features that map, with reasons for the rest ([guide](guides/snowflake.md)). Not a deployable adapter. Values equal the reference evaluator's when the SQL of Snowflake's own library is run in DuckDB. **Not run in a Snowflake account.** | `tests/test_snowflake_code.py` (`snowflake-ml-python` 2.12.0, DuckDB) |
| Migration | Plan only (`fe-spec migration-plan`); no transfer, backfill or cutover. | `crates/featlas-core/src/migration.rs` |
| CLI / MCP / Python bindings | Done locally; transports share `featlas-api`. | `python/tests/test_native.py::test_transport_parity_with_cli` |

While writing these pages, `tests/test_reverse.py` (3 tests), `tests/test_reverse_mcp.py` and
`tests/test_native.py` (16 tests together) and the quality/label subset of
`tests/test_local_spark_differential.py` (11 tests) were run on local Spark 4.0.1 / OpenJDK 21
and passed. Those runs are not recorded under `docs/evidence/`.

## Not implemented in this version

These are reported as `unsupported` or `unverified` by the planner and capability reports; none
is silently emulated.

| Item | How it shows up today | Source |
| --- | --- | --- |
| Databricks job scheduling (`core.scheduling`) | **Deployable, not yet observed.** The generated job (`databricks/job.yml`) is created through the Jobs API by the platform test; the run is blocked by a missing grant (`CREATE VOLUME` on `featlas.synthetic_raw`, for the wheel and project), so the check stays `unverified`. | `databricks.rs` `job_bundle`, `featlas_databricks/jobs.py`, [platform run 42993010899](evidence/databricks-live/platform-run-42993010899/RUN.md) |
| Budget and retention on the target | **Done where measurable** (DECISIONS D13): `max_scan_bytes` and `max_output_rows` enforced by the host with explicit override; cost, memory and concurrency reported as not enforced by the host; retention preflight observed on Unity Catalog in runs 42816483568 and 42847828392 (unproven history reported as a warning). | `runner.py`, `test_local_delta_publication.py`, live suite |
| Live registration of generated Feature Views (`create_features.py`) | Generated and checked locally against the live-verified builder (`tests/test_feature_view_code.py`); not yet run on a workspace | `databricks_fv_code.rs` |
| Learned / custom transform execution | Unsupported by design: contracts are validated, never executed | DECISIONS D7, SEM-CUSTOM-001/002 |
| Live failure/retry tests beyond the publication suite | Open | EVIDENCE milestone 5 |
| ODCS import/validation | Not implemented; a prospective mapping only | [ODCS.md](ODCS.md) |

## Not observed on a live target

From [RUN.md](evidence/databricks-live/RUN.md): Azure Databricks, classic (non-serverless)
clusters, VACUUM/log-retention behaviour, grants beyond the test principal's, scheduling, online
serving.

## Open review items

* **R7 (low):** generated SQL grows quickly for deeply nested number expressions (finite guards
  repeat sub-expressions); bounded by the nesting limit of 24. ([EVIDENCE.md](EVIDENCE.md))
* **Tenant-column residual limit:** a relationship pairing the tenant key with a non-tenant
  column of the same type cannot be detected without column-level tenant metadata
  ([SPEC_FINDINGS.md](SPEC_FINDINGS.md) #7).

## Releases

No release has been made. `rab.yml` declares the packages; see [Releases](releases.md).

## Roadmap (from the records)

The records name these as the next gates; they are not commitments with dates:

1. Deploy and run the generated scheduling job (needs a Jobs-capable scope for the service
   principal) and pin that evidence so `core.scheduling`, and with it `execution_ready`, can
   become live-verified.
2. Run the Azure Databricks gate of the [runbook](DATABRICKS_RUNBOOK.md).
3. Online store / Feature Serving and Feature Views, each with live visibility evidence before a
   capability is reported as supported.
4. After any change to `databricks.rs` or `runner.py`: re-run the live workflow and pin the run
   ([Databricks guide](guides/databricks.md#re-pinning-the-adapter-lock)).
