"""Add the flat clears that replace recursive clears as a layer."""

from __future__ import annotations

import atexit
import pathlib
import shutil
import tempfile

import rerun as rr

TMP_DIR = pathlib.Path(tempfile.mkdtemp())
atexit.register(lambda: shutil.rmtree(TMP_DIR) if TMP_DIR.exists() else None)

with rr.RecordingStream(
    "rerun_example_recursive_clears", recording_id="tracking"
) as rec:
    rec.save(TMP_DIR / "tracking.rrd")
    rec.set_time("frame", sequence=0)
    rec.log("tracked/box", rr.Boxes2D(centers=[0, 0], half_sizes=[1, 1]))
    rec.log("tracked/center", rr.Points2D([0, 0]))
    rec.set_time("frame", sequence=1)
    rec.log("tracked", rr.Clear.from_fields(is_recursive=True))

server = rr.server.Server(temporary=True, datasets={"tracking": TMP_DIR})
client = server.client()

# region: flat_clears_layer
import pyarrow as pa

from rerun.chunk import Chunk

# On Rerun DB, connect to your deployment instead:
# client = rr.catalog.CatalogClient("rerun://api.<stack>.cloud.rerun.io")
dataset = client.get_dataset(name="tracking")

CLEAR = "Clear:is_recursive"


def is_reserved(path: str) -> bool:
    return path.lstrip("/").startswith("__")


def is_descendant(path: str, ancestor: str) -> bool:
    prefix = ancestor.rstrip("/") + "/"
    return (
        path != ancestor
        and path.startswith(prefix)
        and (is_reserved(ancestor) or not is_reserved(path))
    )


def recursive_clear_rows(chunk: Chunk) -> Chunk | None:
    """The recursive `Clear` rows of `chunk`, made flat, with their row IDs."""
    batch = chunk.to_record_batch()
    index = batch.schema.get_field_index(CLEAR)
    column = batch.column(index)
    # A row is recursive when the first value of its cell is `true`.
    is_recursive = [
        bool(cell) and cell[0] is True for cell in column.to_pylist()
    ]
    if not any(is_recursive):
        return None

    batch = batch.filter(is_recursive)
    flat = pa.array([[False]] * batch.num_rows, type=column.type)
    batch = batch.set_column(index, batch.schema.field(index), flat)
    # The batch keeps the chunk's ID and row IDs, so this is a single chunk.
    (rows,) = Chunk.from_record_batch(batch)
    return rows


for segment_id in sorted(dataset.segment_ids()):
    store = dataset.segment_store(segment_id, include_assets=False)
    entity_paths = store.schema().entity_paths()

    flat_clears = []
    for chunk in store.stream().filter(components=CLEAR):
        rows = recursive_clear_rows(chunk)
        if rows is None:
            continue
        for path in entity_paths:
            if is_descendant(path, chunk.entity_path):
                # A new chunk ID, with the same row IDs.
                flat_clears.append(rows.with_entity_path(path))

    if flat_clears:
        dataset.segment(segment_id).write_layer(
            "flat_clears",
            flat_clears,
            on_duplicate=rr.catalog.OnDuplicateSegmentLayer.REPLACE,
        ).wait()
# endregion: flat_clears_layer

for segment_id in sorted(dataset.segment_ids()):
    print(segment_id, sorted(dataset.segment(segment_id).layers()))
