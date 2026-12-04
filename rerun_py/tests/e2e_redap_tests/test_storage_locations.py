from __future__ import annotations

from pathlib import Path
from typing import TYPE_CHECKING

import pytest

if TYPE_CHECKING:
    from rerun.catalog import CatalogClient

    from .conftest import StorageRoles


@pytest.mark.min_rerun_db_version("0.21.0")
def test_storage_location_discovery(catalog_client: CatalogClient, storage_roles: StorageRoles) -> None:
    """Every server reports sorted unique aliases with a configured default."""
    locations = catalog_client.get_storage_locations()
    aliases = [location.alias for location in locations.locations]
    assert aliases == sorted(set(aliases))
    assert locations.default_alias in aliases
    assert not storage_roles.upload.read_only
    assert not storage_roles.scratch.read_only
    assert storage_roles.archive.read_only
    for location in locations.locations:
        if location.region == "local":
            assert Path(location.bucket_name).is_dir()
            assert location.prefix is None
