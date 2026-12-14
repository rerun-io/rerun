from __future__ import annotations

import io
import subprocess
from typing import TYPE_CHECKING, Any, Literal

import pyarrow as pa
import pytest
import rerun as rr
import rerun.blueprint as rrb
from rerun.catalog import NotFoundError, OnDuplicateSegmentLayer
from rerun.chunk import RrdReader
from typing_extensions import assert_never

if TYPE_CHECKING:
    from collections.abc import Iterable
    from pathlib import Path
    from typing import BinaryIO

    from rerun.catalog import DatasetEntry, WriteOperation
    from rerun.chunk import StoreEntry

    from .conftest import EntryFactory

    WriteKind = Literal["segments", "blueprint", "asset"]

pytestmark = pytest.mark.requires_write_access_grants


@pytest.fixture
def recording_file(tmp_path: Path) -> Path:
    path = tmp_path / "recording.rrd"
    with rr.RecordingStream("rerun_example_write", recording_id="embedded") as recording:
        recording.save(path)
        recording.log("points", rr.Points2D([[1, 2]]), static=True)
    return path


@pytest.mark.parametrize("source_kind", ["memoryview", "reader", "iterable"])
def test_write_segment_sources(entry_factory: EntryFactory, recording_file: Path, source_kind: str) -> None:
    source: memoryview | BinaryIO | Iterable[bytes]
    if source_kind == "memoryview":
        source = memoryview(recording_file.read_bytes())
    elif source_kind == "reader":
        source = io.BytesIO(b"skip" + recording_file.read_bytes())
        source.seek(4)
    else:
        data = recording_file.read_bytes()
        source = iter([data[: len(data) // 2], data[len(data) // 2 :]])

    dataset = entry_factory.create_dataset("write")
    operation = dataset.write_segments(source, storage_prefix="write/nested", layer_name="custom")
    result = operation.wait(timeout_secs=30)
    assert result.segment_ids == ["embedded"]
    assert "/__files__/write/nested/" in result.storage_url
    assert result.storage_url.endswith(".rrd")
    assert operation.status() == "succeeded"
    assert dataset.segment("embedded").layers() == {"custom"}


def test_segment_write_layer_replaces_only_the_named_layer(entry_factory: EntryFactory) -> None:
    dataset = entry_factory.create_dataset("replace_layer")

    def scalar(entity: str, frames: list[int], value: int) -> rr.chunk.Chunk:
        return rr.chunk.Chunk.from_columns(
            entity,
            indexes=[rr.TimeColumn("frame", sequence=frames)],
            columns=rr.Scalars.columns(scalars=[value] * len(frames)),
        )

    def read_values(segment_id: str) -> dict[str, list[list[float]]]:
        return (
            dataset
            .filter_segments(segment_id)
            .reader(index="frame")
            .select("/signal:Scalars:scalars", "/score:Scalars:scalars")
            .to_pydict()
        )

    for segment_id in ["first", "second"]:
        dataset.write_segments(scalar("/signal", [0, 1], 1), segment_id=segment_id).wait()
        segment = dataset.segment(segment_id)
        scores = (scalar("/score", [frame], 2) for frame in [0, 1])
        result = segment.write_layer("scores", scores).wait()
        assert result.segment_ids == [segment_id]

    original = {"/signal:Scalars:scalars": [[1.0], [1.0]], "/score:Scalars:scalars": [[2.0], [2.0]]}
    assert read_values("first") == original
    dataset.segment("first").write_layer(
        "scores", scalar("/score", [0, 1], 3), optimize=False, on_duplicate=OnDuplicateSegmentLayer.REPLACE
    ).wait()
    assert read_values("first") == {**original, "/score:Scalars:scalars": [[3.0], [3.0]]}
    assert read_values("second") == original


def test_write_asset_coverage(entry_factory: EntryFactory, recording_file: Path) -> None:
    dataset = entry_factory.create_dataset("assets")
    result = dataset.write_asset(recording_file, name="asset", mode="opt_in", segments=["episode"]).wait()
    assert result.segment_ids == ["asset"]
    assert "/__files__/" in result.storage_url
    assert dataset.assets_for_segment("episode") == ["asset"]
    assert dataset.assets_for_segment("another-episode") == []
    assert dataset.segment_ids() == []


def test_write_blueprint_default(entry_factory: EntryFactory, tmp_path: Path) -> None:
    path = tmp_path / "recording.rbl"
    rrb.Blueprint(rrb.Spatial2DView()).save("rerun_example_write", path)
    dataset = entry_factory.create_dataset("blueprints")
    operation = dataset.write_blueprint(path, name="Diagnostics", set_default=True)
    result = operation.wait()
    [layout_id] = result.segment_ids
    assert "/__files__/" in result.storage_url
    assert dataset.write_blueprint(path).wait().segment_ids != [layout_id]
    default = dataset.default_blueprint()
    assert default is not None and default.id == layout_id and default.name == "Diagnostics"
    assert dataset.segment_ids() == []
    dataset.set_default_blueprint(None)
    assert operation.wait() == result
    assert dataset.default_blueprint() is None


@pytest.mark.parametrize("source_kind", ["file", "chunks"])
@pytest.mark.parametrize("optimize", [False, True])
def test_write_segments_to_blueprint_dataset(
    entry_factory: EntryFactory, tmp_path: Path, source_kind: str, *, optimize: bool
) -> None:
    """A blueprint dataset registers the blueprint of a file, and stores a chunk source as a blueprint."""
    path = tmp_path / "blueprint.rbl"
    rrb.Blueprint(rrb.Spatial2DView()).save("rerun_example_write", path)
    reader = RrdReader(path)
    [blueprint] = reader.blueprints()

    blueprint_dataset = entry_factory.create_dataset("blueprint_segments").blueprint_dataset()
    assert blueprint_dataset is not None
    source = path if source_kind == "file" else reader.stream(store=blueprint)
    result = blueprint_dataset.write_segments(source, segment_id="layout", optimize=optimize).wait(timeout_secs=30)

    assert result.segment_ids == ["layout"]
    assert set(blueprint_dataset.segment("layout").schema().entity_paths()) == set(
        reader.store(store=blueprint).schema().entity_paths()
    )


def test_write_invalid_prefix(entry_factory: EntryFactory) -> None:
    dataset = entry_factory.create_dataset("write_invalid_prefix")
    with pytest.raises(ValueError, match="invalid storage_prefix"):
        dataset.write_segments(io.BytesIO(b"data"), storage_prefix="..")


@pytest.mark.parametrize("optimize", [False, True])
def test_write_invalid_rrd_fails_terminally(entry_factory: EntryFactory, *, optimize: bool) -> None:
    dataset = entry_factory.create_dataset("write_invalid_rrd")
    operation = dataset.write_segments(b"not an rrd", optimize=optimize)
    reason = "invalid RRD for catalog write" if optimize else "failed to register uploaded RRD"
    for _ in range(2):
        with pytest.raises(ValueError, match=reason) as error:
            operation.wait(timeout_secs=30)
        assert ("Staged URL:" in str(error.value)) == (not optimize)
        assert operation.status() == "failed"


def test_write_missing_file(entry_factory: EntryFactory, tmp_path: Path) -> None:
    dataset = entry_factory.create_dataset("write_missing_file")
    operation = dataset.write_segments(tmp_path / "missing.rrd")
    with pytest.raises(OSError, match="failed to open source"):
        operation.wait(timeout_secs=30)
    assert operation.status() == "failed"


def test_write_registration_failure_reports_staged_url(entry_factory: EntryFactory, recording_file: Path) -> None:
    dataset = entry_factory.create_dataset("deleted")
    dataset.delete()
    operation = dataset.write_segments(recording_file)
    with pytest.raises(NotFoundError, match="failed to register uploaded RRD") as error:
        operation.wait(timeout_secs=30)
    assert "Dataset:" in str(error.value)
    assert "Staged URL:" in str(error.value)


STORE_APP_ID = "rerun_example_write_store"

# A verbatim write leaves the choice of the store to the server, and `DataSource.store_id` shipped in Rerun DB 0.21.
UPLOADS = [True, pytest.param(False, marks=pytest.mark.min_rerun_db_version("0.21.0"))]


@pytest.fixture(params=["segments", "blueprint", "asset"])
def write_kind(request: pytest.FixtureRequest) -> WriteKind:
    return request.param  # type: ignore[no-any-return]


def _write(dataset: DatasetEntry, write_kind: WriteKind, source: Any, **kwargs: Any) -> WriteOperation:
    match write_kind:
        case "segments":
            return dataset.write_segments(source, **kwargs)
        case "blueprint":
            return dataset.write_blueprint(source, **kwargs)
        case "asset":
            return dataset.write_asset(source, "asset", **kwargs)
        case _:
            assert_never(write_kind)


def _target_dataset(dataset: DatasetEntry, write_kind: WriteKind) -> DatasetEntry | None:
    """The dataset that a write of `write_kind` to `dataset` registers into."""
    match write_kind:
        case "segments":
            return dataset
        case "blueprint":
            return dataset.blueprint_dataset()
        case "asset":
            return dataset.asset_dataset()
        case _:
            assert_never(write_kind)


def _target_segment_ids(dataset: DatasetEntry, write_kind: WriteKind) -> list[str]:
    target = _target_dataset(dataset, write_kind)
    return [] if target is None else target.segment_ids()


def _registered_entity_paths(dataset: DatasetEntry, write_kind: WriteKind, segment_id: str) -> set[str]:
    target = _target_dataset(dataset, write_kind)
    assert target is not None
    return set(target.segment(segment_id).schema().entity_paths())


def _stores(path: Path, write_kind: WriteKind) -> list[StoreEntry]:
    """The stores of the file at `path` that a write of `write_kind` can register."""
    reader = RrdReader(path)
    return reader.blueprints() if write_kind == "blueprint" else reader.recordings()


def _entity_paths(path: Path, store: StoreEntry) -> set[str]:
    return set(RrdReader(path).store(store=store).schema().entity_paths())


def _scalar_chunk(entity_path: str) -> rr.chunk.Chunk:
    return rr.chunk.Chunk.from_columns(
        entity_path,
        indexes=[rr.TimeColumn("frame", sequence=[0])],
        columns=rr.Scalars.columns(scalars=[1]),
    )


def _save_store(path: Path, write_kind: WriteKind, name: str) -> None:
    """
    Save a store that a write of `write_kind` can register, with entities that no store of another `name` has.

    A recording holds static data only, so it registers as a segment and as an asset alike.
    """
    if write_kind == "blueprint":
        rrb.Blueprint(rrb.Spatial2DView(origin=f"/{name}")).save(STORE_APP_ID, path)
    else:
        with rr.RecordingStream(STORE_APP_ID, recording_id=name) as recording:
            recording.save(path)
            recording.log(f"points_{name}", rr.Points2D([[1, 2]]), static=True)


@pytest.fixture
def single_store_file(tmp_path: Path, write_kind: WriteKind) -> Path:
    path = tmp_path / "single_store.rrd"
    _save_store(path, write_kind, "single")
    return path


@pytest.fixture
def multi_store_file(tmp_path: Path) -> Path:
    """
    Build a file that holds two recordings and two blueprints.

    Each store is written to its own file, and `rerun rrd merge` combines the files into one.
    """
    paths = []
    for name in ["a", "b"]:
        for write_kind in ("segments", "blueprint"):
            path = tmp_path / f"{write_kind}_{name}.rrd"
            _save_store(path, write_kind, name)
            paths.append(path)

    merged_path = tmp_path / "multi_store.rrd"
    subprocess.run(
        ["rerun", "rrd", "merge", *(str(path) for path in paths), "-o", str(merged_path)],
        check=True,
        capture_output=True,
    )
    return merged_path


@pytest.mark.parametrize("optimize", UPLOADS)
def test_write_named_store(
    entry_factory: EntryFactory, single_store_file: Path, write_kind: WriteKind, *, optimize: bool
) -> None:
    """Naming the only store of a file registers it, as a `StoreEntry` with a path and as a tuple with bytes."""
    [store] = _stores(single_store_file, write_kind)
    expected = _entity_paths(single_store_file, store)

    by_entry = entry_factory.create_dataset("write_named_store_entry")
    [segment_id] = _write(by_entry, write_kind, single_store_file, store=store, optimize=optimize).wait().segment_ids
    assert _registered_entity_paths(by_entry, write_kind, segment_id) == expected

    by_tuple = entry_factory.create_dataset("write_named_store_tuple")
    operation = _write(
        by_tuple,
        write_kind,
        single_store_file.read_bytes(),
        store=(store.application_id, store.recording_id),
        optimize=optimize,
    )
    [segment_id] = operation.wait().segment_ids
    assert _registered_entity_paths(by_tuple, write_kind, segment_id) == expected


@pytest.mark.parametrize("optimize", UPLOADS)
def test_write_store_not_in_file(entry_factory: EntryFactory, recording_file: Path, *, optimize: bool) -> None:
    """Naming a store that the file does not hold fails the write, and registers nothing."""
    dataset = entry_factory.create_dataset("write_store_missing")
    operation = dataset.write_segments(recording_file, store=(STORE_APP_ID, "no_such_recording"), optimize=optimize)
    # An optimized write fails before the upload. The server refuses a verbatim one after it: Rerun DB Local refuses
    # the registration call, and Rerun DB fails the registration that the call starts.
    with pytest.raises(ValueError, match="requested .* store .* not found" if optimize else None):
        operation.wait(timeout_secs=30)

    assert operation.status() == "failed"
    assert dataset.segment_ids() == []


@pytest.mark.parametrize("optimize", UPLOADS)
def test_write_every_recording_of_a_file(entry_factory: EntryFactory, tmp_path: Path, *, optimize: bool) -> None:
    """
    Naming each recording of a file registers all of them.

    At most one of the two is the first recording of the file, so a write that ignores `store` fails this test.
    """
    path = tmp_path / "multi_recording.rrd"
    with rr.RecordingStream(STORE_APP_ID, recording_id="recording_a") as first:
        first.save(path)
        first.log("points", rr.Points2D([[0, 0]]))
        with rr.RecordingStream(STORE_APP_ID, recording_id="recording_b") as second:
            second.save(tmp_path / "recording_b.rrd")
            second.log("points", rr.Points2D([[1, 1]]))
        first.log_file_from_path(tmp_path / "recording_b.rrd")
    recordings = RrdReader(path).recordings()
    assert len(recordings) == 2

    dataset = entry_factory.create_dataset("write_store_every_recording")
    for recording in recordings:
        result = dataset.write_segments(path, store=recording, optimize=optimize).wait()
        assert result.segment_ids == [recording.recording_id]

    column = "/points:Points2D:positions"
    table = pa.Table.from_batches(dataset.reader(index="log_time").select("rerun_segment_id", column).collect())
    points = dict(zip(table.column("rerun_segment_id").to_pylist(), table.column(column).to_pylist(), strict=True))
    assert points == {"recording_a": [[0.0, 0.0]], "recording_b": [[1.0, 1.0]]}


@pytest.mark.local_only
@pytest.mark.parametrize("optimize", [True, False])
def test_write_with_store(
    entry_factory: EntryFactory, multi_store_file: Path, write_kind: WriteKind, *, optimize: bool
) -> None:
    """`store` registers another store than the first one, and leaving it out keeps the first one."""
    entity_paths = {store: _entity_paths(multi_store_file, store) for store in _stores(multi_store_file, write_kind)}
    assert len(entity_paths) == 2

    first_dataset = entry_factory.create_dataset("write_store_first")
    [first_id] = _write(first_dataset, write_kind, multi_store_file, optimize=optimize).wait().segment_ids
    first_entity_paths = _registered_entity_paths(first_dataset, write_kind, first_id)
    [other] = [store for store, paths in entity_paths.items() if paths != first_entity_paths]

    dataset = entry_factory.create_dataset("write_store_other")
    [other_id] = _write(dataset, write_kind, multi_store_file, store=other, optimize=optimize).wait().segment_ids
    assert _registered_entity_paths(dataset, write_kind, other_id) == entity_paths[other]


@pytest.mark.local_only
@pytest.mark.parametrize("optimize", [True, False])
def test_write_layer_with_store(entry_factory: EntryFactory, multi_store_file: Path, *, optimize: bool) -> None:
    """A layer holds the store that `store` names, whichever store of the file that is."""
    dataset = entry_factory.create_dataset("write_layer_store")
    for store in _stores(multi_store_file, "segments"):
        segment_id = f"segment_{store.recording_id}"
        dataset.write_segments(_scalar_chunk("/base"), segment_id=segment_id).wait()
        segment = dataset.segment(segment_id)
        result = segment.write_layer("extra", multi_store_file, store=store, optimize=optimize).wait()
        assert result.segment_ids == [segment_id]
        assert set(segment.schema().entity_paths()) == {"/base", *_entity_paths(multi_store_file, store)}


def test_write_store_of_another_kind(entry_factory: EntryFactory, tmp_path: Path, write_kind: WriteKind) -> None:
    """A `StoreEntry` carries its kind, so a write refuses one of another kind than its target dataset registers."""
    other_kind: WriteKind = "segments" if write_kind == "blueprint" else "blueprint"
    path = tmp_path / "other_kind.rrd"
    _save_store(path, other_kind, "other_kind")
    [wrong_kind] = _stores(path, other_kind)
    store_kind, target_kind = ("Recording", "Blueprint") if write_kind == "blueprint" else ("Blueprint", "Recording")

    dataset = entry_factory.create_dataset("write_store_wrong_kind")
    operation = _write(dataset, write_kind, path, store=wrong_kind)
    with pytest.raises(ValueError, match=f"cannot register store {store_kind}:.* stores of kind {target_kind}"):
        operation.wait(timeout_secs=30)

    assert _target_segment_ids(dataset, write_kind) == []


@pytest.mark.local_only
@pytest.mark.parametrize("optimize", [True, False])
def test_write_segments_with_store_to_blueprint_dataset(
    entry_factory: EntryFactory, multi_store_file: Path, *, optimize: bool
) -> None:
    """A blueprint dataset registers blueprints, so `store` names a blueprint of the file there, by entry or by ids."""
    blueprint_dataset = entry_factory.create_dataset("write_store_blueprint_dataset").blueprint_dataset()
    assert blueprint_dataset is not None

    for blueprint in _stores(multi_store_file, "blueprint"):
        selections: dict[str, StoreEntry | tuple[str, str]] = {
            "entry": blueprint,
            "ids": (blueprint.application_id, blueprint.recording_id),
        }
        for name, store in selections.items():
            segment_id = f"{name}_{blueprint.recording_id}"
            blueprint_dataset.write_segments(
                multi_store_file, segment_id=segment_id, store=store, optimize=optimize
            ).wait(timeout_secs=30)
            assert set(blueprint_dataset.segment(segment_id).schema().entity_paths()) == _entity_paths(
                multi_store_file, blueprint
            )


def test_write_store_invalid_arguments(entry_factory: EntryFactory) -> None:
    dataset = entry_factory.create_dataset("write_store_invalid")

    with pytest.raises(TypeError, match="`store` must be"):
        _write(dataset, "segments", b"data", store="recording_a")
    with pytest.raises(TypeError, match="`store` must be"):
        _write(dataset, "segments", b"data", store=[(STORE_APP_ID, "recording_a")])
    with pytest.raises(ValueError, match="cannot be used with chunk sources"):
        _write(dataset, "segments", _scalar_chunk("/signal"), segment_id="episode", store=(STORE_APP_ID, "recording_a"))

    assert dataset.segment_ids() == []
