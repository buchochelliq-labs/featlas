# Snowflake guide

**In plain terms:** FE Atlas can write the Python that creates your features in Snowflake's
Feature Store, and the code that reads a training set from them. You run it yourself, in your
account. FE Atlas never connects to Snowflake.

!!! warning "Status"
    **Not run in a Snowflake account yet.** The values were checked another way: the generated
    code runs with Snowflake's own library (`snowflake-ml-python` 2.12.0), the SQL that library
    writes is run in DuckDB on random rows, and every value must equal the reference evaluator's
    (`python/tests/test_snowflake_code.py`). Permissions, cost, refreshes and how Snowflake itself
    runs the SQL are unproven.

    This is a code writer, not a deployable adapter: there is no Snowflake `implementation` to
    name in a deployment, and no capability report.

## Get the code

```python
from featlas import Project

files = Project.from_path("customer_orders.yaml").snowflake_code("my_deployment")
```

In Rust, `featlas_api::snowflake_code(bytes, format, deployment)`. The deployment says where the
tables are; each `namespace` is `[database, schema]`. Its adapter may be any.

| File | What it is |
| --- | --- |
| `snowflake/<feature set>/create_features.py` | `create_features(session, fs)` registers the feature views; `read_features(df)` turns what they return into the spec's values |
| `snowflake/<feature set>/feature_views.json` | How each feature maps, or why it doesn't |
| `snowflake/persisted_joins/<source>.sql` | The `SELECT` that builds a feature table |
| `snowflake/persisted_joins.json` | What each `SELECT` does not check, or why there is none |
| `snowflake/training_sets/<training set>.py` | `create_training_set(session, fs, features)` |
| `snowflake/training_sets/<training set>.json` | The same as data, with the reasons when there is no code |

## What a value means

* **As of the start of the minute.** Snowflake keeps totals for blocks of time, one minute at the
  smallest, and counts whole blocks only. For a row at 10:15:42 each value is the spec's value at
  10:15:00. It never uses a later row, and for times on a whole minute it is exactly the spec's.
* **Read values with `read_features`** (the training set does it for you). Snowflake gives 0 for a
  total of nothing, and a list for the latest value. The spec tells "no rows" from "rows without a
  value", so the feature views also keep the counts needed to tell them apart: `…_ROWS` and
  `…_VALUES`.
* **Refreshed every hour.** Between refreshes the feature views don't have the newest rows. Change
  `REFRESH`, or pass `refresh_freq`; more often costs more.

## What is left out

A feature that Snowflake would work out differently is not generated. It is listed at the end of
`create_features.py` with the reason:

* rows that arrive later than they happened, or are corrected or withdrawn;
* windows that aren't whole minutes, or don't run from "including" to "excluding";
* distinct counts (Snowflake's feature views only estimate them), and time since the last row;
* values that are calculations, or come from a join or another feature. Join and calculate in a
  feature table instead ([persisted joins](authoring.md));
* "fail when empty", and null policies other than "ignore".

If a training set needs a feature that is left out, its code isn't written either.

## Before you run it

* **Names.** A plain name in one case is written without quotes, so Snowflake finds it as it
  finds `my_table` in a worksheet: kept in capitals. A name in mixed case or with spaces is
  quoted. A table that was created with a *quoted lower-case* name (`"my_table"`) is not found;
  rename it, or give the name in the deployment as it is in capitals.
* **Times** are taken to be UTC without a time zone (`TIMESTAMP_NTZ`).
* **Ties.** When an entity has two rows at the same latest time the spec fails the run; Snowflake
  picks one.
* `create_features` creates dynamic tables, which use the store's warehouse for as long as they
  exist.
