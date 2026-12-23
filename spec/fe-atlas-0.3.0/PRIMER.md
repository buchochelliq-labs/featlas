# FE Atlas spec primer (non-normative)

A plain-language tour of the FE Atlas feature engineering spec, for people who have never read
it. The rules themselves are in [SPECIFICATION.md](SPECIFICATION.md); when this page and that one
disagree, that one wins. The excerpts come from the worked example
[`examples/persisted_join/customer_orders.yaml`](../../examples/persisted_join/customer_orders.yaml).

## The one idea to keep in mind

A feature is a number (or flag, or string) about something, **as of a moment in time**. "Orders
this customer placed in the 7 days before 8 June" is a feature. The spec exists so that this
value is computed the same way everywhere (on a laptop, on Databricks, in a training set, at
prediction time) and never uses information that was not yet known at that moment.

## The building blocks

| Block | In one sentence | Example |
| --- | --- | --- |
| **Source** | A table you read, with its columns and two clocks: when a row happened and when it became visible. | `orders`, `customers` |
| **Entity** | What a feature is about, and the keys that identify it. | `customer` (key `customer_id`) |
| **Relationship** | How two sources join. | each order has one customer |
| **Feature** | How one value is computed: inputs, window, aggregation, and what to return when there is no data. | `customer.order_count_7d` |
| **Feature set** | Features published together as one table. | `customer_order_features` |
| **Consumer** | How an application asks for values. | a batch scoring job |
| **Training set** | Rows to learn from (who, when, the answer) plus the features as of each row's time. | `churn_training` |
| **Deployment** | Where it physically runs: tables, platform, schedule. | `customer_orders_databricks` |
| **Acceptance suite** | Small hand-checked examples that prove the definitions behave. | 10 cases in the example |

Meaning (sources, entities, features...) is kept apart from placement (deployments), so you can
move to another platform without changing what a feature means.

## A feature, read aloud

```yaml
- id: customer.order_count_7d
  entity: customer
  inputs: [{alias: customer_orders, source: customer_orders, columns: [customer_id, order_id, ordered_at]}]
  time:
    window: {lookback_seconds: 604800, lower: inclusive, upper: exclusive}   # [as_of - 7 days, as_of)
    availability: {cutoff: as_of, upper: inclusive}   # only rows visible by as_of
  transform: {kind: aggregate, operation: count, ...}
  missingness:
    empty: {action: value, value: 0}                  # no orders in the window -> 0
```

"For each customer, count their orders whose time is in the 7 days before `as_of`, using only
rows that were visible by `as_of`; if there are none, the answer is 0."

## Three things the spec is strict about (and why)

1. **Two clocks.** A row has an event time (when it happened) and an availability time (when you
   could have seen it). Features use rows *visible* at `as_of`, so a late-arriving row never
   changes history after the fact. This is what makes training data honest.
2. **Empty is not zero, unless you say so.** Every feature declares what an empty window returns
   (a value, null, or an error). Nothing is guessed.
3. **Labels never leak.** In a training set the answer column (the label) may never feed a
   feature, not even through a copy of the same column in another table.

## Joins: persist first, then aggregate

Feature views on most platforms read one table. So a join is saved into a table first (a
*persisted join*), and features aggregate that table. The table says how it is built and where
each column comes from:

```yaml
- id: customer_orders
  persisted_join: {base: orders, relationships: [order_customer]}
  lineage:
    upstream_columns:
    - column: customer_segment
      origin: {source: customers, column: segment}     # copied from customers.segment
```

FE Atlas can write the join `SELECT` for you, and `fe-spec explain` follows the lineage back to
the original tables.

## Writing less: profiles

Most sources and features share the same quality, retention and missingness settings. Put them
in a profile and let objects inherit them; each object then states only what differs:

```yaml
profiles:
  standard_source:
    applies_to: sources
    values: {quality: {null_key_policy: reject, invalid_row_policy: reject, max_lateness_seconds: 86400}}
sources:
- id: orders
  profile: standard_source
```

## Changing things safely

* **Versions and identities.** Every object has an exact version, and FE Atlas computes a
  fingerprint of what each feature means. Renaming a description does not change it; changing a
  window does.
* **Retiring a feature.** Mark it `lifecycle: {status: deprecated, replaced_by: ...}` and anything
  still using it gets a warning; `retired` makes every use an error.
* **Imported, half-known features.** Reverse engineering can record a *draft feature* that lists
  what is missing, with example rows from the old system. Drafts are never run until completed.

## Where to go next

* The rules: [SPECIFICATION.md](SPECIFICATION.md) (section 14 lists what 0.3.0 added) and the
  rule list [SEMANTIC_RULES.md](SEMANTIC_RULES.md).
* The structure: [schema.json](schema.json).
* Trying it: `fe-spec validate`, `fe-spec test`, `fe-spec explain --feature <id>` on the example.
