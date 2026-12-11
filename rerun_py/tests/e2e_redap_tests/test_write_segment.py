from __future__ import annotations

import io
from typing import TYPE_CHECKING

import pytest
import rerun as rr
import rerun.blueprint as rrb
from rerun.catalog import NotFoundError, OnDuplicateSegmentLayer
from rerun.chunk import RrdReader

if TYPE_CHECKING:
    from collections.abc import Iterable
    from pathlib import Path
    from typing import BinaryIO

    from .conftest import EntryFactory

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
    entry_factory: EntryFactory, tmp_path: Path, source_kind: str, optimize: bool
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
def test_write_invalid_rrd_fails_terminally(entry_factory: EntryFactory, optimize: bool) -> None:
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
