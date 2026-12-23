"""Tables are created in the storage location that the caller names, or in the server's default for tables."""

from __future__ import annotations

from pathlib import Path
from typing import TYPE_CHECKING

import pyarrow as pa
import pytest

if TYPE_CHECKING:
    from rerun.catalog import CatalogClient, StorageLocation, TableEntry

    from .conftest import EntryFactory, StorageRoles

SCHEMA = pa.schema([("id", pa.int64()), ("name", pa.utf8())])


def _assert_in_tables_directory(table: TableEntry, location: StorageLocation) -> None:
    """Check that the server created `table` directly under `__tables__/` in `location`."""
    table_id = table.storage_url.rstrip("/").rsplit("/", 1)[-1]
    if location.region == "local":
        assert (Path(location.bucket_name) / "__tables__" / table_id).is_dir()
    else:
        prefix = f"{location.prefix}/" if location.prefix else ""
        assert table.storage_url.rstrip("/") == f"s3://{location.bucket_name}/{prefix}__tables__/{table_id}"


@pytest.mark.min_rerun_db_version("0.22.0")
@pytest.mark.usefixtures("storage_roles")
def test_create_table_in_default_storage_location(catalog_client: CatalogClient, entry_factory: EntryFactory) -> None:
    locations = catalog_client.get_storage_locations()
    (default,) = (location for location in locations.locations if location.alias == locations.table_default_alias)

    table = entry_factory.create_table("table_in_default_location", SCHEMA)

    assert table.storage_location == default.alias
    _assert_in_tables_directory(table, default)
    assert catalog_client.get_table(table.name).storage_location == default.alias


@pytest.mark.min_rerun_db_version("0.22.0")
def test_create_table_in_named_storage_location(
    catalog_client: CatalogClient, entry_factory: EntryFactory, storage_roles: StorageRoles
) -> None:
    scratch = storage_roles.scratch

    table = entry_factory.create_table("table_in_scratch", SCHEMA, _storage_location=scratch.alias)

    assert table.storage_location == scratch.alias
    _assert_in_tables_directory(table, scratch)

    table.append(id=[1, 2, 3], name=["a", "b", "c"])
    table.append(id=[4], name=["d"])
    reopened = catalog_client.get_table(table.name)
    assert reopened.storage_location == scratch.alias
    assert sorted(reopened.reader().to_pydict()["id"]) == [1, 2, 3, 4]

    table.overwrite(id=[10], name=["x"])
    assert reopened.reader().to_pydict()["id"] == [10]


@pytest.mark.min_rerun_db_version("0.22.0")
def test_create_table_in_read_only_storage_location_is_refused(
    catalog_client: CatalogClient, entry_factory: EntryFactory, storage_roles: StorageRoles
) -> None:
    name = entry_factory.apply_prefix("table_in_archive")

    with pytest.raises(PermissionError, match="read-only"):
        catalog_client.create_table(name, SCHEMA, _storage_location=storage_roles.archive.alias)

    assert name not in catalog_client.table_names()


@pytest.mark.min_rerun_db_version("0.22.0")
@pytest.mark.usefixtures("storage_roles")
def test_create_table_in_unknown_storage_location_is_refused(
    catalog_client: CatalogClient, entry_factory: EntryFactory
) -> None:
    name = entry_factory.apply_prefix("table_in_unknown_location")

    with pytest.raises(ValueError, match="unknown storage location"):
        catalog_client.create_table(name, SCHEMA, _storage_location="no-such-location")

    assert name not in catalog_client.table_names()
