from __future__ import annotations

from pathlib import Path
from typing import TYPE_CHECKING

import pytest

from .conftest import is_aws_stack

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

    if not is_aws_stack(request.config):
        return
    stack_id = request.config.getoption("--storage-stack-id")
    by_alias = {location.alias: location for location in locations.locations}
    region_code = {"eu-west-1": "euw1", "us-west-2": "usw2"}[storage_roles.upload.region]
    assert locations.table_default_alias == storage_roles.upload.alias
    for family, region in (
        (f"aws-{region_code}", storage_roles.upload.region),
        ("gcs-eu", "EU"),
        ("r2-eu", "auto"),
    ):
        assert f"{family}-upload" in by_alias, f"missing {family!r} stores, found {sorted(by_alias)}"
        upload = by_alias[f"{family}-upload"]
        for role in ("upload", "scratch", "archive"):
            store = by_alias.pop(f"{family}-{role}")
            assert store.bucket_name == upload.bucket_name
            assert store.region == region
            if stack_id is not None:
                assert store.prefix == f"stack-ctl/{stack_id}/{role}"
            assert store.read_only == (role == "archive")
    for region in ("eu-west-1", "us-west-2"):
        store = by_alias.pop(f"ci-fixtures-{region}")
        assert store.region == region
        assert store.prefix is None
        assert store.read_only
    assert not by_alias, f"unexpected storage locations: {sorted(by_alias)}"
