# Registering: view, register, query

Data files are there to be used: view, register, and query.
Provide the commands and scripts that do all these. Write them in the dataset's README as needed.

## View

The viewer takes the layers as separate arguments, and the blueprint alongside them:

```bash
rerun <filename>.rrd                               # a single .rrd
rerun <base>.rrd <layer1>.rrd … <blueprint>.rbl    # base plus extra layers and the blueprint
```

## Register

Registration puts the recordings in a catalog so they can be queried as a dataset.
Start the server first:

```bash
rerun server # let it running
```

Then register each layer.
Registration has no CLI: it is a Python API, so it lives in a script you write.
Where that script goes is a project decision. Propose the shape that fits the project's layout and let the user confirm it.

```bash
# Example shape only — the project's own script, run after the .rrd files are written.
python scripts/register.py --rrd-dir out/ --dataset my_dataset
```

Pick the method by where the data is:

- On the client: use `dataset.write_segments(path, layer_name=layer).wait()`, or `dataset.segment(segment_id).write_layer(layer, source).wait()` for an existing segment.
- Already readable by the server: use `register` for a list of URIs, or `register_prefix` for a storage prefix. Neither copies the files.

Writes upload a new object on every call, including retries, and by default optimize and upload one recording of a file: the first, unless `store=` names another (needs the 0.46 SDK); use `optimize=False` to upload the entire file unchanged.
See [Write data to a dataset](https://rerun.com/docs/manage/write-data).

### Registering a list of files

The script itself makes these calls:

```python
from rerun.catalog import CatalogClient, OnDuplicateSegmentLayer

# A Rerun server must be running at this URL; 51234 is the default port.
client = CatalogClient("rerun+http://127.0.0.1:51234")
dataset = client.create_dataset("my_dataset", exist_ok=True)

# With one recording per file, its recording_id is the segment ID.
# Use different layer names to register files with the same ID as separate layers.
# Pass `segment_id=[…]`, one per URI, to key them by another id instead.
# Only the first recording of each .rrd registers (Rerun DB Local older than 0.45
# registers all of them); pass `store=[…]`, one per URI, to pick another one (needs
# the 0.46 SDK, and Rerun DB Local 0.45 or Rerun DB 0.21).
dataset.register(
    ["file:///path/to/file.rrd"],
    layer_name="base",
    on_duplicate=OnDuplicateSegmentLayer.REPLACE,
).wait()

# Optional: install a default blueprint for the dataset.
dataset.register_blueprint("file:///path/to/file.rbl", set_default=True, name="default")
```

Three details:

- **Paths are absolute `file://` URIs.** A relative path fails, so build the URI from a resolved path rather than pasting one by hand.
- **`REPLACE` makes re-registration idempotent.** Without it a second run of the same conversion errors on the layers already there.
- **The server URL can be remote.** `rerun+http://127.0.0.1:51234` is the local default; a hosted catalog takes its own `rerun+https://…` URL.
  For a bucket outside AWS, see [S3-compatible storage outside AWS](#s3-compatible-storage-outside-aws).

Call `register` once per layer, with the layer name each set of files was built as.
Using `layer_name="base"` for the URDF layer targets the base layer instead of adding another layer; with `REPLACE`, it replaces the base.

### S3-compatible storage outside AWS

Rerun DB can read RRDs from S3-compatible providers other than AWS, such as Cloudflare R2, Hugging Face, or MinIO.
Register files using the storage location name configured on the Rerun DB deployment:

```python
dataset.register(
    ["s3://my-bucket/episodes/ep_000.rrd"],
    layer_name="base",
    on_duplicate=OnDuplicateSegmentLayer.REPLACE,
    storage_location="r2",  # called object_store_config in older SDKs
).wait()
```

- **The URI keeps the `s3://bucket/key` form.** The named config supplies the provider's endpoint and credentials.
  Rerun DB deployments with configured storage locations can also infer the location from the URI; older deployments need an explicit name for non-AWS stores.
- **Select the location.** `register_prefix`, `register_blueprint`, and `register_asset` also accept `storage_location`; use the alias when the server cannot infer the location from the URI.
- **The name comes from the deployment.** Use `client.get_storage_locations()` to discover aliases and check which are writable.
  If the SDK or server does not support discovery, ask for the configured alias rather than guessing.

To upload a file for later registration, see [Staging files](https://rerun.com/docs/manage/write-data#stage-a-file-before-registering-it).

### Registering a prefix

For up to about 50,000 RRDs already in object storage, `dataset.register_prefix(prefix, layer_name, on_duplicate=…)` sends the whole prefix to the server in one request.
For a prefix in a bucket outside AWS, also pass its storage location (see [S3-compatible storage outside AWS](#s3-compatible-storage-outside-aws)).
This only supports one layer name per call, so prefer to organize each layer under its own prefix.

A `register_prefix` call over too many files fails with `encoded message length too large`.
Past about 50,000 files, list the URIs yourself and call `register` in batches of fewer than 50,000 URIs instead:

- Run a few batches at the same time, and read each batch's results with `handle.iter_results(timeout_secs=…)`, so a failure is reported against its own batch.
- The server rejects a whole request when one RRD in it is unreadable.
  Retry a rejected batch in halves to isolate the bad file and let the rest through.
- Make the run resumable: track each intended `(segment_id, layer_name, URI)` and skip it only when that mapping is already registered.
  A URI can be used by more than one segment or layer.

### Registering from distributed workers

When distributed workers each write one segment's layer (see `post-processing.md`), stage each file and register its URI with `REPLACE`.
Persist the URI and alias for retries to avoid duplicate uploads.

> **Caution:** Concurrent registrations are still improving; too many at once may slow down Rerun DB.
> For a large-scale run, let the workers only write and stage.
> Once all workers are done, aggregate the staged URIs and register them at once as described in [Registering a prefix](#registering-a-prefix).

## View catalog

Once a server is running and a dataset is registered, point the Viewer at your server to browse every recording in the catalog.

```bash
rerun rerun+http://127.0.0.1:51234  # This is the default server URL
```

Here too the URL is only the local default; point it at a remote catalog to browse that one instead.

## Query

Once a server is running and a dataset is registered, the dataset can be queried.
There is no general query that must be done. Depending on user's interest,
use `rerun-catalog-queries` skill (`CatalogClient` → `dataset.reader(…)` → a DataFusion `DataFrame`) to find interesting results.
Read it before shaping a per-episode pipeline, and before assuming a slow query is the catalog's fault.

## Further notes

The project's README and register script should carry real names and paths.
It should include the view command with its actual layer files, the registration script or the command that runs it, and working query examples.
