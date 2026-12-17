"""Create a new dataset from a subset of segments of an existing dataset."""

# region: setup
from __future__ import annotations

from pathlib import Path

import pyarrow as pa
from datafusion import col, lit
from datafusion import functions as F

import rerun as rr

sample_5_path = (
    Path(__file__).parents[4] / "tests" / "assets" / "rrd" / "sample_5"
)

server = rr.server.Server(
    temporary=True, datasets={"sample_dataset": sample_5_path}
)
CATALOG_URL = server.url()
client = rr.catalog.CatalogClient(CATALOG_URL)
# On Rerun DB, connect to your deployment instead:
# client = rr.catalog.CatalogClient("rerun://api.<stack>.cloud.rerun.io")
source_dataset = client.get_dataset(name="sample_dataset")
# endregion: setup


# region: create_sub_dataset
def create_sub_dataset(
    client: rr.catalog.CatalogClient,
    source: rr.catalog.DatasetEntry,
    name: str,
    segment_ids: list[str],
) -> rr.catalog.DatasetEntry:
    """Create a new dataset with a subset of segments from another dataset.

    Parameters
    ----------
    client:
        Catalog client to create the new dataset with.
    source:
        Dataset to take segments from.
    name:
        Name of the new dataset.
    segment_ids:
        IDs of the segments of `source` to include.
    """

    # Look up the storage URL and name of each layer of the selected segments.
    selected = pa.table(
        source
        .manifest()
        .filter(
            F.in_list(col("rerun_segment_id"), [lit(s) for s in segment_ids])
        )
        .select("rerun_storage_url", "rerun_layer_name")
    )

    sub_dataset = client.create_dataset(name)

    uris = selected.column("rerun_storage_url").to_pylist()
    layers = selected.column("rerun_layer_name").to_pylist()

    if uris:
        sub_dataset.register(uris, layer_name=layers).wait()

    return sub_dataset


# endregion: create_sub_dataset

# region: select_segments
# View available segments
print("Available segments:")
print(
    source_dataset
    .segment_table()
    .select("rerun_segment_id")
    .sort("rerun_segment_id")
)

# Select a subset — here we pick the first 3 segments.
all_segment_ids = source_dataset.segment_ids()
subset_ids = all_segment_ids[:3]
# endregion: select_segments

# region: create
sub_dataset = create_sub_dataset(
    client, source_dataset, "my_experiment", subset_ids
)
# endregion: create

# region: verify
print("\nSub-dataset segments:")
print(
    sub_dataset
    .segment_table()
    .select("rerun_segment_id", "rerun_layer_names")
    .sort("rerun_segment_id")
)

print("\nSub-dataset storage URLs:")
print(
    sub_dataset
    .manifest()
    .select("rerun_segment_id", "rerun_layer_name", "rerun_storage_url")
    .sort("rerun_segment_id", "rerun_layer_name")
)
# endregion: verify

# region: cleanup
# When done experimenting, delete the sub-dataset.
# This only removes the dataset entry — the underlying RRD storage is not
# affected.
sub_dataset.delete()
# endregion: cleanup
