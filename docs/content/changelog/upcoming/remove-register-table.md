---
title: "Removed `CatalogClient.register_table()` and the `url` argument of `create_table()`"
type: breaking
---

### Removed `CatalogClient.register_table()` and the `url` argument of `create_table()`

Both were deprecated in 0.46.
The server now always chooses where it stores a [catalog table](../manage/catalog-tables.md#create-a-table):

```python
# Before
table = client.create_table("episode_metrics", schema, url="s3://my-bucket/tables")

# After
table = client.create_table("episode_metrics", schema)
```

The SDK can no longer attach a table that already exists in storage to a catalog.
Create a table and append the data to it instead:

```python
# Before
table = client.register_table("episode_metrics", "s3://my-bucket/tables/episode_metrics")

# After, with the existing data in a `pyarrow.RecordBatchReader`
table = client.create_table("episode_metrics", reader.schema)
table.append(reader)
```

[Rerun DB Local](../manage/rerun-db-local.md) still serves existing Lance tables that you pass at startup, with `-t NAME=PATH` or `tables=` in Python.

In Rust, `register_table` is removed from `re_catalog_client::CatalogClient` and `re_redap_client::ConnectionClient`, and their `create_table` and `create_table_entry` no longer take a `url`.
