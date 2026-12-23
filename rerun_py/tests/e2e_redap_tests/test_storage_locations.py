from __future__ import annotations

from pathlib import Path
from typing import TYPE_CHECKING

import pytest

if TYPE_CHECKING:
    from rerun.catalog import CatalogClient

    from .conftest import StorageRoles


@pytest.mark.min_rerun_db_version("0.21.0")
def test_storage_location_discovery(
    request: pytest.FixtureRequest, catalog_client: CatalogClient, storage_roles: StorageRoles
) -> None:
    """Check alias discovery and, for provisioned AWS stacks, the exact storage layout."""
    locations = catalog_client.get_storage_locations()
    aliases = [location.alias for location in locations.locations]
    assert aliases == sorted(set(aliases))
    assert locations.file_default_alias in aliases
    assert locations.table_default_alias in aliases
    assert not storage_roles.upload.read_only
    assert not storage_roles.scratch.read_only
    assert storage_roles.archive.read_only
    for location in locations.locations:
        if location.region == "local":
            assert Path(location.bucket_name).is_dir()
            assert location.prefix is None

    stack_id = request.config.getoption("--storage-stack-id")
    if stack_id is None:
        return
    by_alias = {location.alias: location for location in locations.locations}
    region_code = {"eu-west-1": "euw1", "us-west-2": "usw2"}[storage_roles.upload.region]
    assert locations.file_default_alias == storage_roles.upload.alias
    assert locations.table_default_alias == storage_roles.upload.alias
    for role, store in (
        ("upload", storage_roles.upload),
        ("scratch", storage_roles.scratch),
        ("archive", storage_roles.archive),
    ):
        assert store.alias == f"aws-{region_code}-{role}"
        by_alias.pop(store.alias)
        assert store.bucket_name == storage_roles.upload.bucket_name
        assert store.region == storage_roles.upload.region
        assert store.prefix == f"{role}/{stack_id}"
        assert store.read_only == (role == "archive")
    for region in ("eu-west-1", "us-west-2"):
        store = by_alias.pop(f"ci-fixtures-{region}")
        assert store.region == region
        assert store.prefix is None
        assert store.read_only
    assert not by_alias, f"unexpected storage locations: {sorted(by_alias)}"
