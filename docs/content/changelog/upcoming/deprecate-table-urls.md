---
title: "Deprecated `CatalogClient.register_table()` and the `url` argument of `create_table()`"
type: breaking
---

### Deprecated `CatalogClient.register_table()` and the `url` argument of `create_table()`

In Python, `CatalogClient.register_table()` and the `url` argument of `CatalogClient.create_table()` still work, but now emit a `DeprecationWarning` and will be removed in a future release.
In Rust, `re_catalog_client::CatalogClient::register_table` is deprecated as well.
They have no replacement yet: if you depend on one of them, please reach out to us.

The experimental `SpanTable.create()` no longer takes a `url` argument:

```python
# Before
spans = SpanTable.create(dataset, "frame", url=table_url)

# After
spans = SpanTable.create(dataset, "frame")
```
