from __future__ import annotations

from datetime import datetime, timezone
from pathlib import Path
from typing import TYPE_CHECKING, Literal
from uuid import uuid4

import numpy as np
import pyarrow as pa
import pytest
import requests
import rerun as rr
from rerun.catalog import AlreadyExistsError

from rerun_bindings import _get_write_access_grant  # noqa: TID251

if TYPE_CHECKING:
    from rerun.catalog import CatalogClient, DatasetEntry

    from .conftest import EntryFactory, StorageRoles


@pytest.fixture
def recording_file(tmp_path: Path) -> tuple[Path, str]:
    path = tmp_path / "recording.rrd"
    recording_id = str(uuid4())
    with rr.RecordingStream("rerun_example_staging", recording_id=recording_id) as recording:
        recording.save(path)
        recording.set_time("step", sequence=0)
        recording.log("value", rr.Scalars(42.0))
        recording.send_property("episode", rr.AnyValues(split="train"))
    return path, recording_id


@pytest.mark.requires_write_access_grants
@pytest.mark.min_rerun_db_version("0.21.0")
def test_named_storage_location(
    entry_factory: EntryFactory, recording_file: tuple[Path, str], storage_roles: StorageRoles
) -> None:
    """Staging and writes honor a named location, stay out of the upload location, and are refused by read-only locations."""
    scratch = storage_roles.scratch
    alias = scratch.alias

    client = entry_factory.client
    path, recording_id = recording_file
    key = f"staging/{uuid4().hex}/staged.rrd"
    uri, confirmed = client.stage(path, key=key, storage_location=alias)
    assert confirmed == alias
    with pytest.raises(PermissionError, match="read-only"):
        client.stage(path, key=key, storage_location=storage_roles.archive.alias)
    staged = entry_factory.create_dataset("staged")
    with pytest.raises(ValueError, match="outside"):
        staged.register([uri], storage_location=storage_roles.upload.alias).wait(timeout_secs=30)
    assert staged.register([uri], storage_location=alias).wait(timeout_secs=30).segment_ids == [recording_id]

    dataset = entry_factory.create_dataset("written")
    prefix = f"writes/{uuid4().hex}"
    result = dataset.write_segments(
        path.read_bytes(), storage_prefix=prefix, storage_location=alias, optimize=False
    ).wait(timeout_secs=30)
    assert result.segment_ids == [recording_id]
    assert result.storage_location == alias
    splits = dataset.segment_table().select("property:episode:split").to_arrow_table().column(0)
    assert splits.to_pylist() == [["train"]]
    if scratch.region == "local":
        scratch_dir = Path(scratch.bucket_name)
        assert uri == (scratch_dir / key).as_uri()
        (written,) = (scratch_dir / "__files__" / prefix).glob("*.rrd")
        assert result.storage_url == written.as_uri()
        assert written.read_bytes() == path.read_bytes()
        assert not (Path(storage_roles.upload.bucket_name) / "__files__" / prefix).exists()

    dataset = entry_factory.create_dataset("default-write")
    locations = client.get_storage_locations()
    default = next(location for location in locations.locations if location.alias == locations.file_default_alias)
    if default.read_only:
        with pytest.raises(PermissionError, match="read-only"):
            dataset.write_segments(path).wait(timeout_secs=30)
    else:
        assert dataset.write_segments(path).wait(timeout_secs=30).storage_location == default.alias


@pytest.mark.requires_write_access_grants
@pytest.mark.min_rerun_db_version("0.22.0")
def test_manifest_reports_storage_locations(
    entry_factory: EntryFactory, recording_file: tuple[Path, str], storage_roles: StorageRoles
) -> None:
    """The manifest names the storage location that holds each layer, whether or not the registration named it."""
    alias = storage_roles.scratch.alias
    path, recording_id = recording_file

    def storage_locations(dataset: DatasetEntry) -> list[dict[str, str | None]]:
        rows: list[dict[str, str | None]] = pa.table(
            dataset.manifest().select("rerun_segment_id", "rerun_storage_location")
        ).to_pylist()
        return rows

    expected = [{"rerun_segment_id": recording_id, "rerun_storage_location": alias}]

    uri, _ = entry_factory.client.stage(path, key=f"staging/{uuid4().hex}/staged.rrd", storage_location=alias)
    named = entry_factory.create_dataset("named")
    named.register([uri], storage_location=alias).wait(timeout_secs=30)
    assert storage_locations(named) == expected

    unnamed = entry_factory.create_dataset("unnamed")
    unnamed.register([uri]).wait(timeout_secs=30)
    assert storage_locations(unnamed) == expected

    written = entry_factory.create_dataset("written")
    written.write_segments(path.read_bytes(), storage_location=alias, optimize=False).wait(timeout_secs=30)
    assert storage_locations(written) == expected


@pytest.mark.requires_write_access_grants
@pytest.mark.parametrize("source_kind", ["str", "path", "bytes"])
def test_stage_and_register(
    catalog_client: CatalogClient, entry_factory: EntryFactory, recording_file: tuple[Path, str], source_kind: str
) -> None:
    path, recording_id = recording_file

    source: str | Path | bytes
    if source_kind == "str":
        source = str(path)
    elif source_kind == "path":
        source = path
    else:
        source = path.read_bytes()

    dataset = entry_factory.create_dataset("staging")
    key = f"staging/{uuid4().hex}/{source_kind}/recording.rrd"
    uri, alias = catalog_client.stage(source, key=key)
    assert dataset.segment_ids() == []

    with pytest.raises(AlreadyExistsError, match="object already exists"):
        catalog_client.stage(source, key=key)

    path.unlink()
    result = dataset.register([uri], storage_location=alias).wait(timeout_secs=30)
    assert result.segment_ids == [recording_id]
    assert dataset.segment_ids() == [recording_id]
    values = pa.Table.from_batches(dataset.reader(index="step").select("/value:Scalars:scalars").collect())
    assert values.column(0).to_pylist() == [[42.0]]


@pytest.mark.requires_write_access_grants
@pytest.mark.parametrize("upload_method", ["single", pytest.param("multipart", marks=pytest.mark.aws_only)])
def test_stage_with_forced_upload_method(
    catalog_client: CatalogClient,
    entry_factory: EntryFactory,
    recording_file: tuple[Path, str],
    upload_method: Literal["single", "multipart"],
) -> None:
    path, recording_id = recording_file
    payload = path.read_bytes()
    key = f"staging/{uuid4().hex}/recording.rrd"
    uri = catalog_client._internal.stage_file(str(path), key=key, upload_method=upload_method, storage_location=None)
    with pytest.raises(AlreadyExistsError):
        catalog_client._internal.stage_bytes(payload, key=key, upload_method=upload_method, storage_location=None)

    bytes_uri = catalog_client._internal.stage_bytes(
        payload, key=f"staging/{uuid4().hex}/recording.rrd", upload_method=upload_method, storage_location=None
    )
    path.unlink()
    for storage_url, alias in (uri, bytes_uri):
        dataset = entry_factory.create_dataset(f"forced_upload_{uuid4().hex}")
        result = dataset.register([storage_url], storage_location=alias).wait(timeout_secs=30)
        assert result.segment_ids == [recording_id]
        values = pa.Table.from_batches(dataset.reader(index="step").select("/value:Scalars:scalars").collect())
        assert values.column(0).to_pylist() == [[42.0]]


@pytest.mark.requires_write_access_grants
@pytest.mark.parametrize(
    "known_size",
    # S3 rejects chunked PUT bodies; only Rerun DB Local accepts unknown-size single requests.
    [True, pytest.param(False, marks=pytest.mark.local_only)],
    ids=["known-size", "unknown-size"],
)
def test_upload_known_and_unknown_size(
    entry_factory: EntryFactory, recording_file: tuple[Path, str], *, known_size: bool
) -> None:
    path, recording_id = recording_file

    payload = path.read_bytes()
    storage_url, _, method, url, header_pairs = _get_write_access_grant(
        entry_factory.client._internal,
        key=f"staging/{uuid4().hex}/recording.rrd",
        size_bytes=len(payload) if known_size else None,
    )
    assert method == "PUT"
    body = payload if known_size else (payload[offset : offset + 1024] for offset in range(0, len(payload), 1024))
    with requests.request(
        method, url, headers=dict(header_pairs), data=body, timeout=30, allow_redirects=False
    ) as response:
        assert response.status_code == 200
        if known_size:
            assert response.request.headers["Content-Length"] == str(len(payload))
            assert "Transfer-Encoding" not in response.request.headers
        else:
            assert "Content-Length" not in response.request.headers
            assert response.request.headers["Transfer-Encoding"] == "chunked"

    path.unlink()
    dataset = entry_factory.create_dataset("upload_size")
    result = dataset.register([storage_url]).wait(timeout_secs=30)
    assert result.segment_ids == [recording_id]
    values = pa.Table.from_batches(dataset.reader(index="step").select("/value:Scalars:scalars").collect())
    assert values.column(0).to_pylist() == [[42.0]]


@pytest.mark.requires_write_access_grants
def test_write_access_grants_prevent_overwrite(entry_factory: EntryFactory, recording_file: tuple[Path, str]) -> None:
    path, recording_id = recording_file
    client = entry_factory.client
    key = f"staging/{uuid4().hex}/recording.rrd"

    first = _get_write_access_grant(client._internal, key=key, size_bytes=None)
    second = _get_write_access_grant(client._internal, key=key, size_bytes=None)
    storage_url = first[0]
    assert storage_url == second[0]
    for grant, payload, expected_status in (
        (first, path.read_bytes(), 200),
        (second, b"overwrite", 412),
    ):
        _, _, method, url, header_pairs = grant
        assert method == "PUT"
        headers = dict(header_pairs)
        assert headers["if-none-match"] == b"*"
        with requests.request(
            method, url, headers=headers, data=payload, timeout=30, allow_redirects=False
        ) as response:
            assert response.status_code == expected_status

    with pytest.raises(AlreadyExistsError, match="object already exists"):
        _get_write_access_grant(client._internal, key=key, size_bytes=None)

    # Register after both PUTs so readback cannot use data cached before the attempted overwrite.
    dataset = entry_factory.create_dataset(f"conditional_upload_{uuid4().hex}")
    result = dataset.register([storage_url]).wait(timeout_secs=30)
    assert result.segment_ids == [recording_id]
    values = pa.Table.from_batches(dataset.reader(index="step").select("/value:Scalars:scalars").collect())
    assert values.column(0).to_pylist() == [[42.0]]
    # TODO(RR-6076): Delete staged objects once staging exposes cleanup; until then use lifecycle expiry.


@pytest.mark.requires_write_access_grants
def test_get_write_access_grant(catalog_client: CatalogClient) -> None:
    key = f"staging/{uuid4().hex}/recording.rrd"
    first = _get_write_access_grant(catalog_client._internal, key=key, size_bytes=None)
    second = _get_write_access_grant(catalog_client._internal, key=key, size_bytes=None)

    assert first[0] == second[0]
    for _, expires_at, method, url, _ in (first, second):
        assert method == "PUT"
        assert url.startswith(("http://", "https://"))
        # Python 3.10 `fromisoformat` rejects the `Z` suffix and fractions that are not 3 or 6 digits.
        expires = np.datetime64(expires_at.removesuffix("Z"), "us").astype(datetime).replace(tzinfo=timezone.utc)
        assert datetime.now(timezone.utc) < expires


@pytest.mark.requires_write_access_grants
@pytest.mark.parametrize("key", ["", "../recording.rrd", "/recording.rrd"])
def test_get_write_access_grant_invalid_key(catalog_client: CatalogClient, key: str) -> None:
    with pytest.raises(ValueError, match="invalid object key"):
        _get_write_access_grant(catalog_client._internal, key=key, size_bytes=None)


@pytest.mark.requires_write_access_grants
@pytest.mark.parametrize("key", ["", "../recording.rrd", "/recording.rrd"])
def test_stage_invalid_key(catalog_client: CatalogClient, key: str) -> None:
    with pytest.raises(ValueError, match="invalid object key"):
        catalog_client.stage(b"data", key=key)


@pytest.mark.requires_write_access_grants
def test_stage_missing_file(catalog_client: CatalogClient, tmp_path: Path) -> None:
    with pytest.raises(OSError, match="failed to open source"):
        catalog_client.stage(tmp_path / "missing.rrd", key="staging/missing.rrd")
