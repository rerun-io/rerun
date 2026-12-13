from __future__ import annotations

from pathlib import Path
from typing import TYPE_CHECKING
from unittest.mock import Mock
from urllib.parse import urlsplit
from urllib.request import url2pathname

import pytest
import rerun as rr
from rerun.catalog import DatasetEntry, WriteOperation, WriteStatus
from rerun.chunk import Chunk, LazyChunkStream, RrdReader

if TYPE_CHECKING:
    from collections.abc import Generator, Iterator


@pytest.fixture
def dataset() -> Generator[DatasetEntry, None, None]:
    with rr.server.Server(temporary=True, host="127.0.0.1") as server:
        yield server.client().create_dataset("chunks")


def test_optimized_chunks_embed_segment_id(dataset: DatasetEntry) -> None:
    chunk = Chunk.from_columns("/scores", indexes=[], columns=rr.Scalars.columns(scalars=[1]))

    result = dataset.write_segments(chunk, segment_id="episode", optimize=True).wait()
    assert result.segment_ids == ["episode"]
    reader = RrdReader(Path(url2pathname(urlsplit(result.storage_url).path)))
    [recording] = reader.recordings()
    assert recording.recording_id == "episode"


@pytest.mark.parametrize("kind", ["asset", "blueprint"])
def test_write_chunk_store_kind(dataset: DatasetEntry, kind: str) -> None:
    chunk = Chunk.from_columns("/scores", indexes=[], columns=rr.Scalars.columns(scalars=[1]))
    operation = dataset.write_asset(chunk, "item") if kind == "asset" else dataset.write_blueprint(chunk)
    result = operation.wait()
    [item_id] = result.segment_ids
    reader = RrdReader(Path(url2pathname(urlsplit(result.storage_url).path)))
    entries = reader.blueprints() if kind == "blueprint" else reader.recordings()
    assert len(entries) == 1 and entries[0].recording_id == item_id
    assert entries[0].application_id == str(dataset.id)
    if kind == "asset":
        assert item_id == "item"


def test_write_chunks_requires_id_and_rejects_empty_stream(dataset: DatasetEntry) -> None:
    chunk = Chunk.from_columns(
        "/scores", indexes=[rr.TimeColumn("frame", sequence=[0])], columns=rr.Scalars.columns(scalars=[1])
    )
    with pytest.raises(ValueError, match="segment_id"):
        dataset.write_segments(chunk)  # type: ignore[call-overload]
    with pytest.raises(ValueError, match="empty"):
        dataset.write_segments(LazyChunkStream.from_iter([]), segment_id="episode")
    assert dataset.segment_ids() == []


def test_chunk_iterator_failure_does_not_register(dataset: DatasetEntry) -> None:
    chunk = Chunk.from_columns(
        "/scores", indexes=[rr.TimeColumn("frame", sequence=[0])], columns=rr.Scalars.columns(scalars=[1])
    )

    def chunks() -> Iterator[Chunk]:
        yield chunk
        raise ValueError("source failed")

    with pytest.raises(ValueError, match="source failed"):
        dataset.write_segments(chunks(), segment_id="episode")
    assert dataset.segment_ids() == []


def test_failed_metadata_update_reports_registration_and_is_not_retried() -> None:
    storage_url = Path("/uploads/dashboard.rbl").as_uri()
    internal = Mock()
    internal.wait.return_value = (["dashboard"], storage_url, None)
    configure = Mock(side_effect=ValueError("blueprint name is taken"))
    operation = WriteOperation(internal, configure)

    for _ in range(2):
        with pytest.raises(ValueError, match="blueprint name is taken") as error:
            operation.wait()
        assert getattr(error.value, "__notes__", None) == [
            f"Registration succeeded but configuration failed.\nSegments: ['dashboard']\nStorage URL: {storage_url}"
        ]
        assert operation.status() == WriteStatus.FAILED
    configure.assert_called_once_with(["dashboard"])
