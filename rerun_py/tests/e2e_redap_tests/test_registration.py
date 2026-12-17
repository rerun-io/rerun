from __future__ import annotations

import os
import subprocess
import tempfile
import time
from typing import TYPE_CHECKING

import pyarrow as pa
import pytest
import rerun as rr
from inline_snapshot import snapshot as inline_snapshot
from rerun.catalog import OnDuplicateSegmentLayer, SegmentRegistrationResult
from rerun.chunk import RrdReader

if TYPE_CHECKING:
    from collections.abc import Callable, Iterator, Sequence
    from pathlib import Path

    import datafusion
    from rerun.catalog import CatalogClient, DatasetEntry

    from e2e_redap_tests.conftest import EntryFactory


@pytest.fixture(scope="function")
def temp_empty_file() -> Iterator[str]:
    fd, tmp_path = tempfile.mkstemp(suffix=".rrd")
    os.close(fd)
    yield f"file://{tmp_path}"
    os.unlink(tmp_path)


@pytest.fixture(scope="function")
def temp_empty_directory() -> Iterator[str]:
    tmp_dir = tempfile.mkdtemp()
    yield f"file://{tmp_dir}"
    os.rmdir(tmp_dir)


@pytest.mark.local_only
def test_registration_invalidargs(
    catalog_client: CatalogClient, temp_empty_file: str, temp_empty_directory: str
) -> None:
    """Tests the url property on the catalog and dataset."""

    ds = catalog_client.create_dataset(
        name="test_registration_invalidargs",
    )

    try:
        with pytest.raises(ValueError, match="no data sources to register"):
            ds.register([])
        with pytest.raises(ValueError, match="no rrd files found in"):
            ds.register_prefix(temp_empty_directory)
        with pytest.raises(ValueError, match="expected prefix / directory but got an object"):
            ds.register_prefix(temp_empty_file)
    finally:
        ds.delete()


@pytest.mark.local_only
def test_register_single_with_wait(
    entry_factory: EntryFactory,
    recording_factory: Callable[[Sequence[str]], list[str]],
) -> None:
    """Test registering a single recording using wait()."""
    recording_id = "01234567-0123-0123-0123-0123456789ab"
    uris = recording_factory([recording_id])

    ds = entry_factory.create_dataset("test_register_single")

    handle = ds.register([uris[0]])
    result = handle.wait()

    assert len(result.segment_ids) == 1
    assert result.segment_ids[0] == recording_id


SCHEMA_CHANGE_SEGMENT_ID = "e2e_schema_change_boxes"
SCHEMA_CHANGE_COMPONENT = "/boxes:Boxes2D:half_sizes"
SCHEMA_CHANGE_NEW_INDEX = "time_schema_change"


def _reader_columns(dataset: DatasetEntry) -> list[str]:
    names: list[str] = dataset.reader(index="time_3").schema().names
    return names


def _dataset_revision(dataset: DatasetEntry) -> int:
    """
    The newest revision of `dataset` this process has observed.

    The reader caches the schema per revision, so a server that reports none (Rerun DB Local) never populates the
    cache and would let every schema-cache test pass without exercising it.
    """
    revision: int | None = dataset._internal._dataset_revision()
    if revision is None:
        pytest.skip("server does not report dataset revisions, so the schema cache is never populated")
    return revision


# Runs in a separate process, so its registration cannot advance this process's revision watermark.
#
# The server promotes a new revision to its query replicas asynchronously, so `wait()` alone does not guarantee that
# the next read observes the change. The task's completion advanced this process's watermark, so the schema fetch
# that follows is stamped with the new revision and the client retries it until a replica serves that revision.
_OTHER_PROCESS_SCRIPT = """
import sys
from rerun.catalog import CatalogClient

url, token, dataset_id, action, target = sys.argv[1:]
dataset = CatalogClient(url=url, token=token or None).get_dataset(id=dataset_id)
if action == "register":
    dataset.register([target]).wait()
elif action == "unregister":
    dataset.unregister(segments_to_drop=[target], layers_to_drop=[]).wait()
else:
    raise ValueError(action)
dataset.schema()
print(dataset._internal._dataset_revision())
"""


@pytest.fixture
def other_process(
    entry_factory: EntryFactory, request: pytest.FixtureRequest
) -> Callable[[DatasetEntry, str, str], int]:
    """
    Mutate a dataset from a fresh client in a separate process, like an unrelated SDK user would.

    Returns the dataset revision the server served to that process after the mutation.
    Background work such as maintenance can promote further revisions, so this process may later observe a newer one.
    """
    import subprocess
    import sys

    token = request.config.getoption("--rerun-db-token") or ""

    def run(dataset: DatasetEntry, action: str, target: str) -> int:
        completed = subprocess.run(
            [
                sys.executable,
                "-c",
                _OTHER_PROCESS_SCRIPT,
                entry_factory.client.url,
                token,
                str(dataset.id),
                action,
                target,
            ],
            capture_output=True,
            text=True,
            timeout=120,
        )
        if completed.returncode != 0:
            pytest.fail(f"other process failed with exit code {completed.returncode}:\n{completed.stderr}")
        return int(completed.stdout.strip().splitlines()[-1])

    return run


_CATCH_UP_TIMEOUT_S = 30.0


def _catch_up(dataset: DatasetEntry, revision: int) -> None:
    """
    Query `dataset` until this process has observed at least `revision`.

    A query is stamped with this process's watermark, so any querier at or past that watermark may serve it.
    A write by another process reaches each querier asynchronously, so a single query is not always enough.
    """
    deadline = time.monotonic() + _CATCH_UP_TIMEOUT_S
    while _dataset_revision(dataset) < revision:
        if time.monotonic() > deadline:
            pytest.fail(f"stuck at dataset revision {_dataset_revision(dataset)}, expected at least {revision}")
        dataset.reader(index="time_3").collect()
        time.sleep(0.2)


def _reader_once_index_exists(dataset: DatasetEntry, index: str) -> datafusion.DataFrame:
    """
    Retry `dataset.reader(index=index)` until `index` appears in the dataset.

    Only the schema refetch on a missing index sends a request here, so the loop makes progress only through it.
    """
    deadline = time.monotonic() + _CATCH_UP_TIMEOUT_S
    while True:
        try:
            return dataset.reader(index=index)
        except ValueError as err:
            if "does not exist in the dataset" not in str(err):
                raise
            if time.monotonic() > deadline:
                pytest.fail(
                    f"index {index!r} still missing after {_CATCH_UP_TIMEOUT_S}s "
                    f"at dataset revision {_dataset_revision(dataset)}"
                )
            time.sleep(0.2)


def test_reader_schema_updates_after_register(entry_factory: EntryFactory, resource_prefix: str) -> None:
    """The reader caches the schema per dataset revision, so a registration on the same handle must show up."""
    dataset = entry_factory.create_dataset("test_reader_schema_updates_after_register")

    dataset.register([resource_prefix + "dataset/file1.rrd"]).wait()
    assert SCHEMA_CHANGE_COMPONENT not in _reader_columns(dataset)
    before = _dataset_revision(dataset)

    dataset.register([resource_prefix + "schema_change/boxes.rrd"]).wait()
    assert _dataset_revision(dataset) > before
    assert SCHEMA_CHANGE_COMPONENT in _reader_columns(dataset)


def test_reader_schema_updates_after_unregister(entry_factory: EntryFactory, resource_prefix: str) -> None:
    """An unregistration on the same handle must invalidate the reader's cached schema."""
    dataset = entry_factory.create_dataset("test_reader_schema_updates_after_unregister")

    dataset.register([resource_prefix + "dataset/file1.rrd", resource_prefix + "schema_change/boxes.rrd"]).wait()
    assert SCHEMA_CHANGE_COMPONENT in _reader_columns(dataset)
    before = _dataset_revision(dataset)

    dataset.unregister(segments_to_drop=[SCHEMA_CHANGE_SEGMENT_ID], layers_to_drop=[]).wait()
    assert _dataset_revision(dataset) > before
    assert SCHEMA_CHANGE_COMPONENT not in _reader_columns(dataset)


def test_reader_schema_updates_after_register_on_other_handle(
    entry_factory: EntryFactory, resource_prefix: str
) -> None:
    """The revision watermark is process-wide, so a registration through another handle must invalidate this one."""
    dataset = entry_factory.create_dataset("test_reader_schema_updates_after_register_on_other_handle")
    other = entry_factory.client.get_dataset(id=dataset.id)

    dataset.register([resource_prefix + "dataset/file1.rrd"]).wait()
    assert SCHEMA_CHANGE_COMPONENT not in _reader_columns(dataset)
    before = _dataset_revision(dataset)

    other.register([resource_prefix + "schema_change/boxes.rrd"]).wait()
    assert _dataset_revision(dataset) > before
    assert SCHEMA_CHANGE_COMPONENT in _reader_columns(dataset)


def test_reader_schema_catches_up_after_register_in_other_process(
    entry_factory: EntryFactory,
    resource_prefix: str,
    other_process: Callable[[DatasetEntry, str, str], int],
) -> None:
    """
    A registration by another process is invisible until some response for the dataset advances the watermark.

    The stale reader must still produce a correct snapshot of the old schema, and queries on the dataset must
    eventually advance the watermark and refresh the next reader.
    """
    dataset = entry_factory.create_dataset("test_reader_schema_catches_up_after_register_in_other_process")

    dataset.register([resource_prefix + "dataset/file1.rrd"]).wait()
    assert SCHEMA_CHANGE_COMPONENT not in _reader_columns(dataset)
    before = _dataset_revision(dataset)

    after = other_process(dataset, "register", resource_prefix + "schema_change/boxes.rrd")
    assert after > before

    # Nothing in this process has talked to the dataset since, so the cache is still served.
    stale_reader = dataset.reader(index="time_3")
    assert SCHEMA_CHANGE_COMPONENT not in stale_reader.schema().names
    assert _dataset_revision(dataset) == before

    # The stale schema is the projection, so the result is the old columns over the current data.
    batches = stale_reader.collect()
    assert sum(batch.num_rows for batch in batches) > 0
    assert SCHEMA_CHANGE_COMPONENT not in stale_reader.schema().names

    _catch_up(dataset, after)
    assert SCHEMA_CHANGE_COMPONENT in _reader_columns(dataset)


def test_reader_schema_survives_unregister_in_other_process(
    entry_factory: EntryFactory,
    resource_prefix: str,
    other_process: Callable[[DatasetEntry, str, str], int],
) -> None:
    """A reader built from a cached schema that lists since-dropped data must still complete its query."""
    dataset = entry_factory.create_dataset("test_reader_schema_survives_unregister_in_other_process")

    dataset.register([resource_prefix + "dataset/file1.rrd", resource_prefix + "schema_change/boxes.rrd"]).wait()
    assert SCHEMA_CHANGE_COMPONENT in _reader_columns(dataset)
    before = _dataset_revision(dataset)

    after = other_process(dataset, "unregister", SCHEMA_CHANGE_SEGMENT_ID)
    assert after > before

    stale_reader = dataset.reader(index="time_3")
    assert SCHEMA_CHANGE_COMPONENT in stale_reader.schema().names
    assert _dataset_revision(dataset) == before

    # The reader's schema is fixed when it is built, but its query requests are stamped when they are sent. Catching
    # up first keeps a querier that has not yet applied the unregister from serving the dropped segment.
    _catch_up(dataset, after)

    # The dropped column is projected from the stale schema but has no data left to fill it.
    table = pa.Table.from_batches(stale_reader.collect(), schema=stale_reader.schema())
    assert table.num_rows > 0
    assert table[SCHEMA_CHANGE_COMPONENT].null_count == table.num_rows
    assert SCHEMA_CHANGE_SEGMENT_ID not in table["rerun_segment_id"].to_pylist()

    assert SCHEMA_CHANGE_COMPONENT not in _reader_columns(dataset)


def test_reader_on_index_registered_in_other_process(
    entry_factory: EntryFactory,
    resource_prefix: str,
    other_process: Callable[[DatasetEntry, str, str], int],
) -> None:
    """
    Asking for an index the cached schema lacks must refetch the schema instead of failing.

    Rejecting the index sends no request, so nothing else would ever advance the revision watermark and the handle
    would keep rejecting an index that exists.
    """
    dataset = entry_factory.create_dataset("test_reader_on_index_registered_in_other_process")

    dataset.register([resource_prefix + "dataset/file1.rrd"]).wait()
    assert SCHEMA_CHANGE_NEW_INDEX not in _reader_columns(dataset)
    before = _dataset_revision(dataset)

    after = other_process(dataset, "register", resource_prefix + "schema_change/new_index.rrd")
    assert after > before
    assert _dataset_revision(dataset) == before

    with pytest.raises(ValueError, match="does not exist in the dataset"):
        dataset.reader(index="no_such_index")

    reader = _reader_once_index_exists(dataset, SCHEMA_CHANGE_NEW_INDEX)
    assert SCHEMA_CHANGE_NEW_INDEX in reader.schema().names
    # Not `>= after`: the registration's own revision already has the index, and `after` may include later
    # background promotions.
    assert _dataset_revision(dataset) > before
    assert sum(batch.num_rows for batch in reader.collect()) > 0


@pytest.mark.local_only
def test_register_single_with_iter_results(
    entry_factory: EntryFactory,
    recording_factory: Callable[[Sequence[str]], list[str]],
) -> None:
    """Test registering a single recording using iter_results()."""
    recording_id = "11111111-1111-1111-1111-111111111111"
    uris = recording_factory([recording_id])

    ds = entry_factory.create_dataset("test_register_iter")

    handle = ds.register([uris[0]])
    results = list(handle.iter_results())

    assert len(results) == 1
    result = results[0]

    assert isinstance(result, SegmentRegistrationResult)
    assert result.uri == uris[0]
    assert result.segment_id == recording_id
    assert result.error is None
    assert result.is_success is True


@pytest.mark.local_only
def test_register_batch(
    entry_factory: EntryFactory,
    recording_factory: Callable[[Sequence[str]], list[str]],
) -> None:
    """Test registering multiple recordings in a single call."""
    recording_ids = [
        "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
        "cccccccc-cccc-cccc-cccc-cccccccccccc",
    ]
    uris = recording_factory(recording_ids)

    ds = entry_factory.create_dataset("test_register_batch")

    handle = ds.register(uris)
    result = handle.wait()

    assert len(result.segment_ids) == 3
    assert sorted(result.segment_ids) == sorted(recording_ids)


@pytest.mark.local_only
def test_register_unregister_batch(
    entry_factory: EntryFactory,
    recording_factory: Callable[[Sequence[str]], list[str]],
) -> None:
    """Test registering multiple recordings in a single call, then unregistering some of them."""
    recording_ids = [
        "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
        "cccccccc-cccc-cccc-cccc-cccccccccccc",
    ]
    uris = recording_factory(recording_ids)

    ds = entry_factory.create_dataset("test_register_unregister_batch")

    handle = ds.register(uris)
    result = handle.wait()

    assert len(result.segment_ids) == 3
    assert sorted(result.segment_ids) == sorted(recording_ids)

    df = ds.segment_table()
    assert df.count() == 3
    table = df.to_arrow_table()
    segment_ids = table.column("rerun_segment_id").to_pylist()
    assert sorted(segment_ids) == sorted(recording_ids)

    df = ds.filter_contents("/points").reader(index="log_time").sort("rerun_segment_id").drop("log_time")
    assert str(df) == inline_snapshot("""\
┌───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┐
│ METADATA:                                                                                                         │
│ * version: 0.1.6                                                                                                  │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ┌──────────────────────────────────────┬──────────────────────┬─────────────────────────────────────────────────┐ │
│ │ rerun_segment_id                     ┆ log_tick             ┆ /points:Points2D:positions                      │ │
│ │ ---                                  ┆ ---                  ┆ ---                                             │ │
│ │ type: non-null Utf8                  ┆ type: Int64          ┆ type: List(FixedSizeList(2 x non-null Float32)) │ │
│ │                                      ┆ index_name: log_tick ┆ archetype: Points2D                             │ │
│ │                                      ┆ kind: index          ┆ component: Points2D:positions                   │ │
│ │                                      ┆                      ┆ component_type: Position2D                      │ │
│ │                                      ┆                      ┆ entity_path: /points                            │ │
│ │                                      ┆                      ┆ kind: data                                      │ │
│ ╞══════════════════════════════════════╪══════════════════════╪═════════════════════════════════════════════════╡ │
│ │ aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa ┆ 0                    ┆ [[0.0, 0.0]]                                    │ │
│ ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤ │
│ │ bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb ┆ 0                    ┆ [[1.0, 1.0]]                                    │ │
│ ├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤ │
│ │ cccccccc-cccc-cccc-cccc-cccccccccccc ┆ 0                    ┆ [[2.0, 2.0]]                                    │ │
│ └──────────────────────────────────────┴──────────────────────┴─────────────────────────────────────────────────┘ │
└───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┘\
""")

    ds.unregister(segments_to_drop=[recording_ids[0], recording_ids[2]], layers_to_drop=[]).wait()

    df = ds.segment_table()
    assert df.count() == 1
    table = df.to_arrow_table()
    segment_ids = table.column("rerun_segment_id").to_pylist()
    assert segment_ids == [recording_ids[1]]

    df = ds.filter_contents("/points").reader(index="log_time").sort("rerun_segment_id").drop("log_time")
    assert str(df) == inline_snapshot("""\
┌───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┐
│ METADATA:                                                                                                         │
│ * version: 0.1.6                                                                                                  │
├╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
│ ┌──────────────────────────────────────┬──────────────────────┬─────────────────────────────────────────────────┐ │
│ │ rerun_segment_id                     ┆ log_tick             ┆ /points:Points2D:positions                      │ │
│ │ ---                                  ┆ ---                  ┆ ---                                             │ │
│ │ type: non-null Utf8                  ┆ type: Int64          ┆ type: List(FixedSizeList(2 x non-null Float32)) │ │
│ │                                      ┆ index_name: log_tick ┆ archetype: Points2D                             │ │
│ │                                      ┆ kind: index          ┆ component: Points2D:positions                   │ │
│ │                                      ┆                      ┆ component_type: Position2D                      │ │
│ │                                      ┆                      ┆ entity_path: /points                            │ │
│ │                                      ┆                      ┆ kind: data                                      │ │
│ ╞══════════════════════════════════════╪══════════════════════╪═════════════════════════════════════════════════╡ │
│ │ bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb ┆ 0                    ┆ [[1.0, 1.0]]                                    │ │
│ └──────────────────────────────────────┴──────────────────────┴─────────────────────────────────────────────────┘ │
└───────────────────────────────────────────────────────────────────────────────────────────────────────────────────┘\
""")


@pytest.mark.local_only
def test_register_batch_with_iter_results(
    entry_factory: EntryFactory,
    recording_factory: Callable[[Sequence[str]], list[str]],
) -> None:
    """Test batch registration with iter_results() streaming."""
    recording_ids = [
        "dddddddd-dddd-dddd-dddd-dddddddddddd",
        "eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee",
        "ffffffff-ffff-ffff-ffff-ffffffffffff",
    ]
    uris = recording_factory(recording_ids)

    ds = entry_factory.create_dataset("test_batch_iter")

    handle = ds.register(uris)
    results = list(handle.iter_results())

    assert len(results) == 3

    for result in results:
        assert isinstance(result, SegmentRegistrationResult)
        assert result.is_success is True
        assert result.segment_id is not None
        assert result.error is None

    # Build expected mapping of uri -> segment_id
    expected_segment_ids = dict(zip(uris, recording_ids, strict=False))

    for result in results:
        assert result.segment_id == expected_segment_ids[result.uri]


@pytest.mark.local_only
def test_register_with_layer_name(
    entry_factory: EntryFactory,
    recording_factory: Callable[[Sequence[str]], list[str]],
) -> None:
    """Test registration with custom layer_name parameter."""
    recording_id = "22222222-2222-2222-2222-222222222222"
    uris = recording_factory([recording_id])

    ds = entry_factory.create_dataset("test_layer_name")

    handle = ds.register([uris[0]], layer_name="custom_layer")
    result = handle.wait()

    assert len(result.segment_ids) == 1
    assert result.segment_ids[0] == recording_id
    assert ds.segment(recording_id).layers() == {"custom_layer"}


@pytest.mark.local_only
def test_register_batch_with_different_layers(
    entry_factory: EntryFactory,
    recording_factory: Callable[[Sequence[str]], list[str]],
) -> None:
    """Test batch registration with different layer names for each URI."""
    recording_ids = [
        "33333333-3333-3333-3333-333333333333",
        "44444444-4444-4444-4444-444444444444",
    ]
    uris = recording_factory(recording_ids)

    ds = entry_factory.create_dataset("test_diff_layers")

    handle = ds.register(uris, layer_name=["layer_a", "layer_b"])
    result = handle.wait()

    assert len(result.segment_ids) == 2
    assert sorted(result.segment_ids) == sorted(recording_ids)
    assert ds.segment(recording_ids[0]).layers() == {"layer_a"}
    assert ds.segment(recording_ids[1]).layers() == {"layer_b"}


@pytest.mark.local_only
def test_register_layer_name_length_mismatch(
    entry_factory: EntryFactory,
    recording_factory: Callable[[Sequence[str]], list[str]],
) -> None:
    """Test that mismatched layer_name list length raises ValueError."""
    recording_ids = [
        "55555555-5555-5555-5555-555555555555",
        "66666666-6666-6666-6666-666666666666",
        "77777777-7777-7777-7777-777777777777",
    ]
    uris = recording_factory(recording_ids)

    ds = entry_factory.create_dataset("test_mismatch")

    with pytest.raises(ValueError, match="must be the same length"):
        ds.register(uris, layer_name=["layer_a", "layer_b"])  # 3 URIs, 2 layers


@pytest.mark.local_only
def test_register_with_segment_id(
    entry_factory: EntryFactory,
    recording_factory: Callable[[Sequence[str]], list[str]],
) -> None:
    """Recordings register under the given segment IDs, and one recording can be a layer of several segments."""
    recording_ids = [
        "88888888-8888-8888-8888-888888888888",
        "99999999-9999-9999-9999-999999999999",
    ]
    base_uri, patch_uri = recording_factory(recording_ids)

    ds = entry_factory.create_dataset("test_segment_id")

    result = ds.register([base_uri, base_uri], segment_id=["segment_a", "segment_b"]).wait()
    assert sorted(result.segment_ids) == ["segment_a", "segment_b"]

    ds.register([patch_uri, patch_uri], layer_name="patch", segment_id=["segment_a", "segment_b"]).wait()
    assert sorted(ds.segment_ids()) == ["segment_a", "segment_b"]
    assert ds.segment("segment_a").layers() == {"base", "patch"}
    assert ds.segment("segment_b").layers() == {"base", "patch"}


@pytest.mark.local_only
def test_register_segment_id_length_mismatch(
    entry_factory: EntryFactory,
    recording_factory: Callable[[Sequence[str]], list[str]],
) -> None:
    uris = recording_factory(["aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"])

    ds = entry_factory.create_dataset("test_segment_id_mismatch")

    with pytest.raises(ValueError, match="must be the same length"):
        ds.register(uris, segment_id=["segment_a", "segment_b"])
    with pytest.raises(TypeError, match="must be a list"):
        ds.register(uris, segment_id="segment_a")  # type: ignore[call-overload]


MULTI_STORE_APP_ID = "rerun_example_multi_store"


@pytest.fixture(scope="function")
def multi_store_rrd_factory(tmp_path: Path) -> Callable[[Sequence[tuple[str, str]]], Path]:
    """
    Build an RRD that holds one recording per `(application_id, recording_id)`, plus one blueprint.

    Recording number `i` logs the point `[i, i]`.
    Each store is written to its own file, and `rerun rrd merge` combines the files into one RRD.
    """

    def create_rrd(recordings: Sequence[tuple[str, str]]) -> Path:
        paths = []
        for i, (application_id, recording_id) in enumerate(recordings):
            path = tmp_path / f"store_{i}.rrd"
            with rr.RecordingStream(application_id, recording_id=recording_id) as rec:
                rec.save(path)
                rec.log("points", rr.Points2D([[i, i]]))
            paths.append(path)

        blueprint_path = tmp_path / "blueprint.rbl"
        rr.blueprint.Blueprint(rr.blueprint.Spatial2DView(origin="/points")).save(MULTI_STORE_APP_ID, blueprint_path)
        paths.append(blueprint_path)

        rrd_path = tmp_path / "multi_store.rrd"
        subprocess.run(
            ["rerun", "rrd", "merge", *(str(path) for path in paths), "-o", str(rrd_path)],
            check=True,
            capture_output=True,
        )
        return rrd_path

    return create_rrd


def _points_by_segment(ds: DatasetEntry) -> dict[str, list[list[float]]]:
    """The points of each segment of a dataset whose segments each hold a single row of `/points`."""
    column = "/points:Points2D:positions"
    table = pa.Table.from_batches(ds.reader(index="log_time").select("rerun_segment_id", column).collect())
    return dict(zip(table.column("rerun_segment_id").to_pylist(), table.column(column).to_pylist(), strict=True))


@pytest.mark.min_rerun_db_version("0.21.0")  # `DataSource.store_id` shipped in Rerun DB 0.21
def test_register_every_store_of_a_resource_file(entry_factory: EntryFactory, resource_prefix: str) -> None:
    """
    Naming each recording of a file by its application ID and recording ID registers all of them.

    At most one of the two is the first recording of the file, so a server that ignores `store` fails this test.
    """
    uri = resource_prefix + "multi_store/multi_store.rrd"
    application_id = "rerun_example_e2e_multi_store"

    ds = entry_factory.create_dataset("test_store_resource")
    result = ds.register(
        [uri, uri],
        store=[(application_id, "e2e_multi_store_a"), (application_id, "e2e_multi_store_b")],
    ).wait()

    assert sorted(result.segment_ids) == ["e2e_multi_store_a", "e2e_multi_store_b"]
    assert _points_by_segment(ds) == {"e2e_multi_store_a": [[0.0, 0.0]], "e2e_multi_store_b": [[1.0, 1.0]]}


@pytest.mark.min_rerun_db_version("0.21.0")  # `DataSource.store_id` shipped in Rerun DB 0.21
def test_register_store_not_in_a_resource_file(entry_factory: EntryFactory, resource_prefix: str) -> None:
    """
    Naming a store that the file does not hold fails the registration, in either kind of dataset.

    Rerun DB Local refuses the call, and Rerun DB fails the registration that the call starts.
    """
    uri = resource_prefix + "multi_store/multi_store.rrd"
    application_id = "rerun_example_e2e_multi_store"

    ds = entry_factory.create_dataset("test_store_resource_missing")
    with pytest.raises(ValueError):
        ds.register([uri], store=[(application_id, "no_such_recording")]).wait()
    assert ds.segment_ids() == []

    # The tuple names a blueprint store there, and the file holds no blueprint of that name.
    blueprint_ds = ds.blueprint_dataset()
    assert blueprint_ds is not None
    with pytest.raises(ValueError):
        blueprint_ds.register([uri], store=[(application_id, "e2e_multi_store_a")]).wait()


@pytest.mark.local_only
def test_register_with_store(
    entry_factory: EntryFactory,
    recording_factory: Callable[[Sequence[str]], list[str]],
    multi_store_rrd_factory: Callable[[Sequence[tuple[str, str]]], Path],
) -> None:
    """`store` registers a recording other than the first one, and `None` keeps the first one."""
    recording_ids = ["recording_a", "recording_b"]
    rrd_path = multi_store_rrd_factory([(MULTI_STORE_APP_ID, recording_id) for recording_id in recording_ids])
    uri = rrd_path.absolute().as_uri()

    first_ds = entry_factory.create_dataset("test_store_first")
    [first_id] = first_ds.register([uri]).wait().segment_ids
    assert first_id in recording_ids

    [other] = [recording for recording in RrdReader(rrd_path).recordings() if recording.recording_id != first_id]
    [single_uri] = recording_factory(["single_recording"])

    ds = entry_factory.create_dataset("test_store_other")
    result = ds.register([uri, single_uri], store=[other, None]).wait()

    assert sorted(result.segment_ids) == sorted([other.recording_id, "single_recording"])
    point = float(recording_ids.index(other.recording_id))
    assert _points_by_segment(ds)[other.recording_id] == [[point, point]]


@pytest.mark.local_only
@pytest.mark.parametrize("as_tuples", [False, True])
def test_register_every_store_of_a_file(
    entry_factory: EntryFactory,
    multi_store_rrd_factory: Callable[[Sequence[tuple[str, str]]], Path],
    *,
    as_tuples: bool,
) -> None:
    """Repeating a URI, once per recording, registers every recording of the file."""
    recording_ids = ["recording_a", "recording_b", "recording_c"]
    rrd_path = multi_store_rrd_factory([(MULTI_STORE_APP_ID, recording_id) for recording_id in recording_ids])
    uri = rrd_path.absolute().as_uri()

    recordings = RrdReader(rrd_path).recordings()
    assert len(recordings) == 3

    ds = entry_factory.create_dataset("test_store_every")
    if as_tuples:
        store = [(recording.application_id, recording.recording_id) for recording in recordings]
        result = ds.register([uri] * 3, store=store).wait()
    else:
        result = ds.register([uri] * 3, store=recordings).wait()

    assert sorted(result.segment_ids) == recording_ids
    assert _points_by_segment(ds) == {
        "recording_a": [[0.0, 0.0]],
        "recording_b": [[1.0, 1.0]],
        "recording_c": [[2.0, 2.0]],
    }


@pytest.mark.local_only
def test_register_stores_sharing_a_recording_id(
    entry_factory: EntryFactory,
    multi_store_rrd_factory: Callable[[Sequence[tuple[str, str]]], Path],
) -> None:
    """Two recordings of a file that share a recording ID both register, under distinct segment IDs."""
    app_ids = ["rerun_example_multi_store_a", "rerun_example_multi_store_b"]
    rrd_path = multi_store_rrd_factory([(app_id, "shared") for app_id in app_ids])
    uri = rrd_path.absolute().as_uri()
    store = [(app_id, "shared") for app_id in app_ids]

    ds = entry_factory.create_dataset("test_store_shared_id")

    with pytest.raises(ValueError, match="duplicate segment layers in request"):
        ds.register([uri, uri], store=store)

    result = ds.register([uri, uri], store=store, segment_id=["from_a", "from_b"]).wait()

    assert sorted(result.segment_ids) == ["from_a", "from_b"]
    assert _points_by_segment(ds) == {"from_a": [[0.0, 0.0]], "from_b": [[1.0, 1.0]]}


@pytest.mark.local_only
def test_register_store_not_in_file(
    entry_factory: EntryFactory,
    multi_store_rrd_factory: Callable[[Sequence[tuple[str, str]]], Path],
) -> None:
    """Naming a store that the file does not hold, or a store of another kind than the dataset, is refused."""
    rrd_path = multi_store_rrd_factory([(MULTI_STORE_APP_ID, "recording_a")])
    uri = rrd_path.absolute().as_uri()
    [blueprint] = RrdReader(rrd_path).blueprints()

    ds = entry_factory.create_dataset("test_store_missing")

    with pytest.raises(ValueError, match="not found in the RRD"):
        ds.register([uri], store=[(MULTI_STORE_APP_ID, "no_such_recording")])
    with pytest.raises(ValueError, match="not found in the RRD"):
        ds.register([uri], store=[("rerun_example_no_such_app", "recording_a")])
    with pytest.raises(ValueError, match="cannot register store"):
        ds.register([uri], store=[blueprint])

    assert ds.segment_ids() == []


@pytest.mark.local_only
def test_register_blueprint_store(
    entry_factory: EntryFactory,
    multi_store_rrd_factory: Callable[[Sequence[tuple[str, str]]], Path],
) -> None:
    """In a blueprint dataset, an `(application_id, recording_id)` tuple names a blueprint store."""
    rrd_path = multi_store_rrd_factory([(MULTI_STORE_APP_ID, "recording_a")])
    uri = rrd_path.absolute().as_uri()
    [blueprint] = RrdReader(rrd_path).blueprints()

    blueprint_ds = entry_factory.create_dataset("test_store_blueprint").blueprint_dataset()
    assert blueprint_ds is not None

    with pytest.raises(ValueError, match="not found in the RRD"):
        blueprint_ds.register([uri], store=[(MULTI_STORE_APP_ID, "recording_a")])

    result = blueprint_ds.register([uri], store=[(blueprint.application_id, blueprint.recording_id)]).wait()
    assert result.segment_ids == [blueprint.recording_id]


@pytest.mark.local_only
def test_register_store_invalid_arguments(
    entry_factory: EntryFactory,
    multi_store_rrd_factory: Callable[[Sequence[tuple[str, str]]], Path],
) -> None:
    rrd_path = multi_store_rrd_factory([(MULTI_STORE_APP_ID, "recording_a"), (MULTI_STORE_APP_ID, "recording_b")])
    uri = rrd_path.absolute().as_uri()
    recordings = RrdReader(rrd_path).recordings()

    ds = entry_factory.create_dataset("test_store_invalid")

    with pytest.raises(ValueError, match="must be the same length"):
        ds.register([uri], store=recordings)
    with pytest.raises(TypeError, match="must be a list"):
        ds.register([uri], store=recordings[0])  # type: ignore[call-overload]
    with pytest.raises(TypeError, match="each item of `store`"):
        ds.register([uri], store=["recording_a"])  # type: ignore[list-item]
    with pytest.raises(TypeError, match="each item of `store`"):
        ds.register([uri, uri], store=(MULTI_STORE_APP_ID, "recording_a"))  # type: ignore[arg-type]

    assert ds.segment_ids() == []


# TODO(RR-3177): we should fix our server implementations such that this test passes
@pytest.mark.skip
@pytest.mark.local_only
def test_register_same_segment_id(
    entry_factory: EntryFactory,
    recording_factory: Callable[[Sequence[str]], list[str]],
) -> None:
    """Test that mismatched layer_name list length raises ValueError."""
    recording_ids = [
        "55555555-5555-5555-5555-555555555555",
        "66666666-6666-6666-6666-666666666666",
        "66666666-6666-6666-6666-666666666666",
        "77777777-7777-7777-7777-777777777777",
    ]
    uris = recording_factory(recording_ids)

    ds = entry_factory.create_dataset("test_mismatch")

    handle = ds.register(uris)
    result = handle.wait()  # should succeed and return 3 segment ids

    assert len(result.segment_ids) == 3
    assert set(result.segment_ids) == set(recording_ids)

    # TODO(RR-3177): we need to extend the APIs for this
    # assert result.failed_uris == [uris[2]]
    # assert "duplicate segment id" in result.something_something_error_message


@pytest.mark.local_only
def test_register_conflicting_schema(entry_factory: EntryFactory, tmp_path: Path) -> None:
    """Test that two RRDs with conflicting schemas are not allowed to be registered to a dataset."""

    import pyarrow as pa

    seg_1_path = tmp_path / "segment1.rrd"
    seg_2_path = tmp_path / "segment2.rrd"

    with rr.RecordingStream("rerun_example_conflicting_schema", recording_id="segment1") as rec:
        rec.save(seg_1_path)
        rec.log("/data", rr.AnyValues(test=pa.array([1.0, 2.0, 3.0], type=pa.float64())))

    with rr.RecordingStream("rerun_example_conflicting_schema", recording_id="segment2") as rec:
        rec.save(seg_2_path)
        rec.log("/data", rr.AnyValues(test=pa.array([1.0, 2.0, 3.0], type=pa.float32())))

    dataset = entry_factory.create_dataset("test_conflicting_schema")

    with pytest.raises(ValueError, match="schema"):
        dataset.register([seg_1_path.as_uri(), seg_2_path.as_uri()]).wait()


@pytest.mark.local_only
def test_register_conflicting_property_schema(entry_factory: EntryFactory, tmp_path: Path) -> None:
    """Test that two RRDs with conflicting schemas are not allowed to be registered to a dataset."""

    import pyarrow as pa

    seg_1_path = tmp_path / "segment1.rrd"
    seg_2_path = tmp_path / "segment2.rrd"

    with rr.RecordingStream("rerun_example_conflicting_schema", recording_id="segment1") as rec:
        rec.save(seg_1_path)
        rec.send_property("prop", rr.AnyValues(test=pa.array([1.0, 2.0, 3.0], type=pa.float64())))

    with rr.RecordingStream("rerun_example_conflicting_schema", recording_id="segment2") as rec:
        rec.save(seg_2_path)
        rec.send_property("prop", rr.AnyValues(test=pa.array([1.0, 2.0, 3.0], type=pa.float32())))

    dataset = entry_factory.create_dataset("test_conflicting_property_schema")

    with pytest.raises(ValueError, match="schema"):
        dataset.register([seg_1_path.as_uri(), seg_2_path.as_uri()]).wait()


@pytest.mark.local_only
def test_failed_registration_not_in_segment_table(entry_factory: EntryFactory, tmp_path: Path) -> None:
    """Test that a failed segment registration does not show up in the segment table (separate segment id)."""

    import pyarrow as pa

    seg_1_path = tmp_path / "segment1.rrd"
    seg_2_path = tmp_path / "segment2.rrd"

    with rr.RecordingStream("rerun_example_conflicting_schema", recording_id="segment1") as rec:
        rec.save(seg_1_path)
        rec.send_property("prop", rr.AnyValues(test=pa.array([1.0, 2.0, 3.0], type=pa.float64())))

    with rr.RecordingStream("rerun_example_conflicting_schema", recording_id="segment2") as rec:
        rec.save(seg_2_path)
        rec.send_property("prop", rr.AnyValues(test=pa.array([1.0, 2.0, 3.0], type=pa.float32())))

    dataset = entry_factory.create_dataset("test_conflicting_property_schema")

    dataset.register([seg_1_path.as_uri()]).wait()

    with pytest.raises(ValueError, match="schema"):
        dataset.register([seg_2_path.as_uri()]).wait()

    # Verify it's segment1 (the successful one), not segment2 (the failed one)
    segment_ids = dataset.segment_ids()
    assert segment_ids == ["segment1"], f"Expected only segment1, got {segment_ids}"


@pytest.mark.local_only
def test_failed_layer_registration_is_not_listed(entry_factory: EntryFactory, tmp_path: Path) -> None:
    """Test that a failed layer registration shows up in neither the segment table nor the manifest."""

    import pyarrow as pa

    base_path = tmp_path / "base.rrd"
    extra_path = tmp_path / "extra.rrd"

    # Both use the same recording_id (segment1) but different layer names
    with rr.RecordingStream("rerun_example_conflicting_schema", recording_id="segment1") as rec:
        rec.save(base_path)
        rec.send_property("prop", rr.AnyValues(test=pa.array([1.0, 2.0, 3.0], type=pa.float64())))

    with rr.RecordingStream("rerun_example_conflicting_schema", recording_id="segment1") as rec:
        rec.save(extra_path)
        rec.send_property("prop", rr.AnyValues(test=pa.array([1.0, 2.0, 3.0], type=pa.float32())))

    dataset = entry_factory.create_dataset("test_failed_layer_not_in_segment_table")

    # Register base layer - should succeed
    dataset.register([base_path.as_uri()], layer_name="base").wait()

    # Register extra layer with conflicting schema - should fail
    with pytest.raises(ValueError, match="schema"):
        dataset.register([extra_path.as_uri()], layer_name="extra").wait()

    assert dataset.segment_ids() == ["segment1"]
    assert dataset.segment("segment1").layers() == {"base"}

    # Rerun DB keeps the failed layer as a manifest row, which `manifest()` must hide.
    layers = pa.table(dataset.manifest().select("rerun_segment_id", "rerun_layer_name")).to_pylist()
    assert layers == [{"rerun_segment_id": "segment1", "rerun_layer_name": "base"}]


def test_manifest(readonly_test_dataset: DatasetEntry, rerun_db_predates: Callable[[str], bool]) -> None:
    """The manifest has one row per layer, keeps the schema hash, and hides the diagnostic columns."""
    from datafusion import col

    manifest = readonly_test_dataset.manifest()

    expected_columns = {
        "rerun_segment_id",
        "rerun_layer_name",
        "rerun_storage_url",
        "rerun_storage_location",
        "rerun_registration_time",
        "rerun_last_updated_at",
        "rerun_num_chunks",
        "rerun_size_bytes",
        "rerun_schema_sha256",
    }
    # TODO(ab): Expect the column from every server once the oldest supported Rerun DB is 0.22.
    if rerun_db_predates("0.22.0"):
        expected_columns.remove("rerun_storage_location")

    # Exact, so that a column the server starts sending cannot become public API unnoticed.
    assert {name for name in manifest.schema().names if name.startswith("rerun_")} == expected_columns

    projected = pa.table(manifest.select("rerun_segment_id", "rerun_layer_name", "rerun_schema_sha256"))
    assert projected.column_names == ["rerun_segment_id", "rerun_layer_name", "rerun_schema_sha256"]
    assert projected["rerun_schema_sha256"].type == pa.binary(32)
    assert projected["rerun_schema_sha256"].null_count == 0

    segment_ids = projected["rerun_segment_id"].to_pylist()
    layers = list(zip(segment_ids, projected["rerun_layer_name"].to_pylist(), strict=True))
    assert len(layers) == len(set(layers)), "one row per layer of each segment"
    assert sorted(set(segment_ids)) == sorted(readonly_test_dataset.segment_ids())

    segment_id = segment_ids[0]
    filtered = pa.table(manifest.filter(col("rerun_segment_id") == segment_id).select("rerun_segment_id"))
    assert set(filtered["rerun_segment_id"].to_pylist()) == {segment_id}


def test_manifest_diagnostic_data(readonly_test_dataset: DatasetEntry) -> None:
    manifest = readonly_test_dataset._manifest(include_diagnostic_data=True)
    assert {"rerun_registration_status", "rerun_layer_type"} <= set(manifest.schema().names)

    statuses = pa.table(manifest.select("rerun_registration_status")).column(0).to_pylist()

    assert statuses
    assert set(statuses) == {"done"}
    assert readonly_test_dataset.manifest().count() == len(statuses)


@pytest.mark.local_only
def test_register_duplicate_error_behavior(
    entry_factory: EntryFactory,
    recording_factory: Callable[[Sequence[str]], list[str]],
) -> None:
    """Test that registering duplicate segments with on_duplicate='error' (default) raises an error."""
    recording_id = "88888888-8888-8888-8888-888888888888"
    uris = recording_factory([recording_id])

    ds = entry_factory.create_dataset("test_dup_error")

    # First registration should succeed
    handle = ds.register([uris[0]], on_duplicate=OnDuplicateSegmentLayer.ERROR)
    result = handle.wait()
    assert len(result.segment_ids) == 1
    assert result.segment_ids[0] == recording_id

    # Second registration of the same segment is accepted, and its task fails
    with pytest.raises(ValueError, match="already exists"):
        ds.register([uris[0]], on_duplicate=OnDuplicateSegmentLayer.ERROR).wait()

    assert ds.segment_ids() == [recording_id]


@pytest.mark.local_only
def test_register_duplicate_ignore_behavior(
    entry_factory: EntryFactory,
    recording_factory: Callable[[Sequence[str]], list[str]],
) -> None:
    """Test that registering duplicate segments with on_duplicate='ignore' keeps the original data."""
    recording_id = "99999999-9999-9999-9999-999999999999"
    # Create two recordings with the same ID but different data
    # uris[0] has points [[0, 0]], uris[1] has points [[1, 1]]
    uris = recording_factory([recording_id, recording_id])

    ds = entry_factory.create_dataset("test_dup_ignore")

    # First registration
    handle = ds.register([uris[0]], on_duplicate=OnDuplicateSegmentLayer.SKIP)
    result = handle.wait()
    assert len(result.segment_ids) == 1
    assert result.segment_ids[0] == recording_id

    # Verify the first recording's data is present (points [[0, 0]])
    points = _get_points_data(ds)
    assert points == [[0.0, 0.0]], f"Expected [[0.0, 0.0]] but got {points}"

    # Second registration should succeed but not replace the data
    handle = ds.register([uris[1]], on_duplicate=OnDuplicateSegmentLayer.SKIP)
    result = handle.wait()
    # The result still contains the segment_id even though it was skipped
    assert len(result.segment_ids) == 1

    # Verify only one segment exists
    segment_ids = ds.segment_ids()
    assert len(segment_ids) == 1
    assert segment_ids[0] == recording_id

    # Verify the data is still from the first registration (points [[0, 0]])
    points = _get_points_data(ds)
    assert points == [[0.0, 0.0]], f"Expected [[0.0, 0.0]] (original data) but got {points}"


@pytest.mark.local_only
def test_register_duplicate_replace_behavior(
    entry_factory: EntryFactory,
    recording_factory: Callable[[Sequence[str]], list[str]],
) -> None:
    """Test that registering duplicate segments with on_duplicate='replace' replaces the original data."""
    recording_id = "aaaabbbb-aaaa-bbbb-aaaa-bbbbaaaabbbb"
    # Create two recordings with the same ID but different data
    # uris[0] has points [[0, 0]], uris[1] has points [[1, 1]]
    uris = recording_factory([recording_id, recording_id])

    ds = entry_factory.create_dataset("test_dup_replace")

    # First registration
    handle = ds.register([uris[0]], on_duplicate=OnDuplicateSegmentLayer.REPLACE)
    result = handle.wait()
    assert len(result.segment_ids) == 1
    assert result.segment_ids[0] == recording_id

    # Verify the first recording's data is present (points [[0, 0]])
    points = _get_points_data(ds)
    assert points == [[0.0, 0.0]], f"Expected [[0.0, 0.0]] but got {points}"

    # Second registration should succeed and replace the data
    handle = ds.register([uris[1]], on_duplicate=OnDuplicateSegmentLayer.REPLACE)
    result = handle.wait()
    assert len(result.segment_ids) == 1

    # Verify only one segment exists (not duplicated)
    segment_ids = ds.segment_ids()
    assert len(segment_ids) == 1
    assert segment_ids[0] == recording_id

    # Verify the data is now from the second registration (points [[1, 1]])
    points = _get_points_data(ds)
    assert points == [[1.0, 1.0]], f"Expected [[1.0, 1.0]] (replaced data) but got {points}"


@pytest.mark.local_only
def test_register_intra_request_duplicates(
    entry_factory: EntryFactory,
    recording_factory: Callable[[Sequence[str]], list[str]],
) -> None:
    """Test that intra-request duplicates (same segment in one call) always fail, regardless of on_duplicate mode."""
    recording_id = "ccccdddd-cccc-dddd-cccc-ddddccccdddd"
    uris = recording_factory([recording_id, recording_id])

    for on_duplicate in OnDuplicateSegmentLayer:
        ds = entry_factory.create_dataset(f"test_intra_dup_{on_duplicate.value}")

        with pytest.raises(ValueError, match="duplicate segment layers in request") as exc_info:
            ds.register(uris, on_duplicate=on_duplicate)

        error_message = str(exc_info.value)
        for uri in uris:
            assert uri in error_message, f"Expected URI {uri} in error message: {error_message}"


@pytest.mark.aws_only
def test_registration_crossregion(catalog_client: CatalogClient) -> None:
    """Tests whether stacks can access S3 buckets cross region when config'd to do so."""

    # known dataset prefixes
    usw2 = "s3://rerun-datasets-curated-446437544659-us-west-2-an/test-resources/dataset/"
    euw1 = "s3://rerun-datasets-curated-446437544659-eu-west-1-an/test-resources/dataset/"

    ds = catalog_client.create_dataset(
        name="test_registration_crossregion_usw2",
    )
    try:
        handle = ds.register_prefix(usw2).wait()
        assert len(handle.segment_ids) == 20, (
            f"Expected 20 segments to be registered from {usw2} , got {len(handle.segment_ids)}"
        )
    finally:
        ds.delete()

    ds = catalog_client.create_dataset(
        name="test_registration_crossregion_euw1",
    )
    try:
        handle = ds.register_prefix(euw1).wait()
        assert len(handle.segment_ids) == 20, (
            f"Expected 20 segments to be registered from {euw1} , got {len(handle.segment_ids)}"
        )
    finally:
        ds.delete()


@pytest.mark.aws_only
def test_registration_footerless(catalog_client: CatalogClient) -> None:
    """Tests whether registration of footerless datasets fails as expected on Rerun DB."""

    dataset_url = "s3://rerun-datasets-curated-446437544659-us-west-2-an/test-resources/dataset-footerless/"
    expected_msg = "try running `rerun rrd migrate`"

    ds = catalog_client.create_dataset(
        name="test_registration_footerless",
    )

    try:
        import re

        with pytest.raises(ValueError, match=re.escape(expected_msg)):
            ds.register_prefix(dataset_url).wait()
    finally:
        ds.delete()


def _get_points_data(ds: DatasetEntry) -> list[list[float]]:
    """Helper to extract points data from a dataset."""
    import pyarrow as pa

    batches = ds.reader(index="log_time").select("/points:Points2D:positions").collect()
    table = pa.Table.from_batches(batches)
    positions_column = table.column("/points:Points2D:positions")
    # Extract all point coordinates from the nested list structure
    # The structure is: list of rows, each row is a list of points, each point is [x, y]
    points = []
    for chunk in positions_column.chunks:
        for row in chunk:
            if row is not None:
                points.extend(row.as_py())
    return points


# ---------------------------------------------------------------------------
# schema-compatibility contract (see also RR-4429)
# ---------------------------------------------------------------------------
# This parametric test cements which nested-schema drifts between partitions the
# server accepts (and the read-time widener in `align_record_batch_to_schema`
# adapts) vs. which ones registration rejects outright.
#
# Note on Union rejection: it's currently a conservative over-reject — any Union
# anywhere in a *changed* field fails registration. See
# `union_over_rejected_when_only_a_sibling_widens` in
# `crates/utils/re_arrow_util/src/lib.rs` for the pinned edge case.
#


def _write_rrd(path: Path, recording_id: str, column_type: object) -> None:
    """Write a single-row RRD at `path` whose `/data.value` column has the given arrow type."""
    import pyarrow as pa

    # Planted a 3-element array of the target type; exact values don't matter for
    # the schema contract, only the type does.
    data = pa.array([None, None, None], type=column_type)
    with rr.RecordingStream("rerun_example_schema_contract", recording_id=recording_id) as rec:
        rec.save(path)
        rec.log("/data", rr.AnyValues(value=data))


def _register_rrds_with_types(
    entry_factory: EntryFactory,
    tmp_path: Path,
    dataset_name: str,
    column_types: Sequence[object],
) -> DatasetEntry:
    """Register one RRD per column-type into a fresh dataset. Raises on registration failure."""
    uris: list[str] = []
    for i, ty in enumerate(column_types):
        p = tmp_path / f"segment{i}.rrd"
        _write_rrd(p, f"segment{i}", ty)
        uris.append(p.as_uri())
    dataset = entry_factory.create_dataset(dataset_name)
    dataset.register(uris).wait()
    return dataset


def _schema_contract_cases() -> list[tuple[str, list[object], str]]:
    """Build the parametric case table lazily so pyarrow is only imported when tests actually run."""
    import pyarrow as pa

    # widening struct is accepted, the narrow struct's missing field
    # is null-filled client-side
    struct_wide = pa.struct([
        pa.field("a", pa.int32()),
        pa.field("b", pa.int32()),
        pa.field("c", pa.int32()),
    ])
    struct_narrow = pa.struct([
        pa.field("a", pa.int32()),
        pa.field("b", pa.int32()),
    ])

    # non-nullable lists can be widened to nullable
    list_nullable_inner = pa.list_(pa.field("item", pa.int32(), nullable=True))
    list_non_null_inner = pa.list_(pa.field("item", pa.int32(), nullable=False))

    # null can be promoted to any type, the reader fills in nulls
    typed_int = pa.int32()
    null_typed = pa.null()

    # List of things that can be widened, can also be widened
    list_wide = pa.list_(struct_wide)
    list_narrow = pa.list_(struct_narrow)

    # list of a widening struct
    list_of_struct_wide = pa.list_(struct_wide)
    list_of_struct_narrow = pa.list_(struct_narrow)

    # identical FSLs pass through via the aligner's fast-path (leaf-equality)
    fsl_identical = pa.list_(pa.int32(), 3)

    # rejected: different widths of the same primitive
    int32_t = pa.int32()
    int64_t = pa.int64()

    # rejected at registration: different lengths of fixed-size list
    fsl_3 = pa.list_(pa.int32(), 3)
    fsl_4 = pa.list_(pa.int32(), 4)

    # rejected at registration: FSL with differing inner nullability
    fsl_inner_non_null = pa.list_(pa.field("item", pa.int32(), nullable=False), 3)
    fsl_inner_nullable = pa.list_(pa.field("item", pa.int32(), nullable=True), 3)

    # rejected at registration: dictionary vs. non-dictionary of the same value type
    dict_utf8 = pa.dictionary(pa.int32(), pa.string())
    utf8_t = pa.string()

    # identical Map/Dictionary pass through
    map_t = pa.map_(pa.string(), pa.int32())
    dict_utf8_identical = pa.dictionary(pa.int32(), pa.string())

    # rejected at registration: Map with different value types
    map_t_int32 = pa.map_(pa.string(), pa.int32())
    map_t_int64 = pa.map_(pa.string(), pa.int64())

    # Union is covered by Rust unit tests in re_arrow_util — pyarrow has no
    # sequence-to-array path for unions, and Rerun's SDK doesn't emit them.

    return [
        # -- adapts ---------------------------------------------------------
        ("struct_widening", [struct_wide, struct_narrow], "adapts"),
        ("nullability_widening", [list_nullable_inner, list_non_null_inner], "adapts"),
        ("null_promotion", [typed_int, null_typed], "adapts"),
        ("list_inner_widened", [list_wide, list_narrow], "adapts"),
        ("struct_widening_inside_list", [list_of_struct_wide, list_of_struct_narrow], "adapts"),
        ("fixed_size_list_identical", [fsl_identical, fsl_identical], "adapts"),
        ("map_identical", [map_t, map_t], "adapts"),
        ("dictionary_identical", [dict_utf8_identical, dict_utf8_identical], "adapts"),
        ("primitive_change", [int32_t, int64_t], "rejected"),
        ("fixed_size_list_length", [fsl_3, fsl_4], "rejected"),
        ("fsl_inner_nullability_drift", [fsl_inner_non_null, fsl_inner_nullable], "rejected"),
        ("dictionary_value_type", [dict_utf8, utf8_t], "rejected"),
        ("map_value_type_drift", [map_t_int32, map_t_int64], "rejected"),
    ]


@pytest.mark.local_only
@pytest.mark.parametrize(
    "case,column_types,outcome",
    _schema_contract_cases(),
    ids=lambda v: v if isinstance(v, str) else None,
)
def test_schema_compatibility_contract(
    entry_factory: EntryFactory,
    tmp_path: Path,
    case: str,
    column_types: Sequence[object],
    outcome: str,
) -> None:
    """
    Cement the contract between what the server accepts and what the read-time widener adapts.

    Each case registers two RRDs with the given column types into a single dataset. The two
    RRDs are paired such that one is a valid "narrowing" of the other — in the "adapts" cases
    the server's merge logic produces a union schema and the reader null-pads the narrower
    partition up to it; in the "rejected" cases the server refuses the second partition.
    """
    dataset_name = f"test_schema_contract_{case}"

    if outcome == "rejected":
        with pytest.raises(ValueError, match="schema"):
            _register_rrds_with_types(entry_factory, tmp_path, dataset_name, column_types)
        return

    assert outcome == "adapts"
    dataset = _register_rrds_with_types(entry_factory, tmp_path, dataset_name, column_types)

    # Reading must not raise. The merged schema is the union, narrower-partition rows
    # are null-filled by `align_record_batch_to_schema`.
    df = dataset.filter_contents("/data").reader(index="log_time").collect()
    n_rows = sum(batch.num_rows for batch in df)
    assert n_rows > 0, f"expected at least one row after adaptation, got zero for case {case}"


@pytest.mark.local_only
def test_read_older_segment_after_struct_gains_non_nullable_child(entry_factory: EntryFactory, tmp_path: Path) -> None:
    """Rows from a segment without a struct child read back as nulls once a later segment adds it non-nullable."""
    before = pa.struct([pa.field("a", pa.int32(), nullable=False)])
    after = pa.struct([
        pa.field("a", pa.int32(), nullable=False),
        pa.field("source", pa.string(), nullable=False),
    ])

    uris = []
    for name, data in [
        ("before", pa.array([{"a": 1}], type=before)),
        ("after", pa.array([{"a": 2, "source": "x"}], type=after)),
    ]:
        path = tmp_path / f"{name}.rrd"
        with rr.RecordingStream("rerun_example_schema_contract", recording_id=name) as rec:
            rec.save(path)
            rec.log("/data", rr.AnyValues(value=data))
        uris.append(path.as_uri())

    dataset = entry_factory.create_dataset("test_struct_gains_non_nullable_child")
    for uri in uris:
        dataset.register([uri]).wait()

    table = pa.Table.from_batches(dataset.filter_contents("/data").reader(index="log_time").collect())
    assert table.num_rows == 2
