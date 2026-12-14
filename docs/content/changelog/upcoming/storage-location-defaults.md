---
title: "Storage locations report separate defaults for files and tables"
type: breaking
---

### Storage locations report separate defaults for files and tables

[`CatalogClient.get_storage_locations()`](../manage/storage-locations.md) now returns a default for files (such as recordings) and a default for tables.
In Python, `StorageLocations.default_alias` still works, but emits a `DeprecationWarning` and will be removed in a future release:

```python
locations = client.get_storage_locations()

# Before
locations.default_alias

# After
locations.file_default_alias
locations.table_default_alias
```

In Rust, the `default_alias` field of `re_catalog_client::StorageLocations` is replaced by `file_default_alias` and `table_default_alias`.
