---
title: Staging returns the storage location
hidden: true
type: breaking
---

### Staging returns the storage location

The experimental [`CatalogClient.stage()`](https://ref.rerun.io/docs/python/stable/common/catalog/#rerun.catalog.CatalogClient.stage) now returns the uploaded object's URL and its storage location alias instead of just the URL.
The alias is `None` when the server does not report one.
The Rust catalog client's `stage` and `stage_opt` methods have the same change.

Before:

```python
uri = client.stage("recording.rrd", key="runs/recording.rrd")
dataset.register([uri]).wait()
```

After:

```python
uri, alias = client.stage("recording.rrd", key="runs/recording.rrd")
dataset.register([uri], storage_location=alias).wait()
```
