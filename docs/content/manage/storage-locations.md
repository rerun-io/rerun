---
title: Storage locations
order: 275
description: Find and choose where data is stored
---

A storage location tells catalogs where to read or write data.
On [Rerun DB](../rerun-db/overview.md), a location typically points to a bucket and an optional prefix in your object storage.
On [Rerun DB Local](rerun-db-local.md), it points to a directory on the server's filesystem.

## Find available locations

[Log in to Rerun DB](../rerun-db/onboarding.md#connect-to-rerun-db), then connect and list its locations:

```python
import rerun as rr

client = rr.catalog.CatalogClient("rerun://api.<stack>.cloud.rerun.io")
print(client.get_storage_locations())
```

Replace `<stack>` with the name of your Rerun DB stack.
For [Rerun DB Local](rerun-db-local.md), connect to `rerun+http://localhost:51234` instead.
A Rerun DB deployment might return:

<!-- NOLINT_START -->
```text
StorageLocations
  Alias                 Name              Region     Bucket                  Prefix        Access
  --------------------  ----------------  ---------  ----------------------  ------------  ----------
  archive               Robot archive     us-east-1  robot-fleet-archive     old_episodes  read-only
  curation              Curated episodes  us-west-1  robot-fleet-recordings  curated       read-write
  recordings (default)  Robot recordings  us-west-1  robot-fleet-recordings  uploads       read-write
```
<!-- NOLINT_END -->

- **Alias** is the short-hand identifier of a storage location that you can pass to SDK functions.
  Aliases are unique within a Rerun DB deployment.
- **Name** is the optional human-readable display name for a storage location.

In this example, the `recordings` alias points to the `uploads` prefix in the `robot-fleet-recordings` bucket.
The `(default)` marker shows which location is used when you write without specifying an alias.
The `archive` location in this example is read-only: you can read existing data there, but you can't upload new data to it.

In Python, `client.get_storage_locations()` returns the same information.
Its `.locations` lists the locations, `.file_default_alias` identifies the default for files, such as recordings, and `.table_default_alias` the default for [catalog tables](catalog-tables.md).

## Choose where to write

Pass a writable alias to `storage_location` when [writing data](write-data.md).
Omit it to use the default location.

```python
result = dataset.write_segments("episode.rrd", storage_location="curation").wait()
print(result.storage_location)
```

`write_asset()` and `write_blueprint()` also accept a storage location.
These writes land under `__files__/` in the location, followed by the optional `storage_prefix`.
`client.stage()` writes the exact key you pass instead.

[`create_table()`](catalog-tables.md#create-a-table) always uses the default location for tables. <!-- TODO(RR-6355): show `create_table(storage_location=)` once it is public -->
The server chooses the table's path, under `__tables__/` in the location.
`table.storage_location` reports the alias of the location that holds a table.

## Use data already in a location

When [registering existing data](write-data.md#register-files-already-in-storage), you can pass a location alias explicitly.
If you omit the alias, the server infers the storage configuration from the URL.

The `rerun_storage_location` column of [`dataset.manifest()`](https://ref.rerun.io/docs/python/stable/catalog/#rerun.catalog.DatasetEntry.manifest) shows the alias recorded for each layer.

For Rerun DB bucket permissions, direct browser reads, and multipart uploads, see [Object stores](../rerun-db/object-stores.md).
