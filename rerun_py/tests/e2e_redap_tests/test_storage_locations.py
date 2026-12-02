from __future__ import annotations

from dataclasses import asdict
from typing import TYPE_CHECKING

import pytest

if TYPE_CHECKING:
    from rerun.catalog import CatalogClient


def test_storage_location_discovery(request: pytest.FixtureRequest) -> None:
    remote = bool(request.config.getoption("--redap-url"))
    if remote and not request.config.getoption("--storage-location-fixture"):
        pytest.skip("requires Rerun DB with the storage-keychain fixture mounted")

    catalog_client: CatalogClient = request.getfixturevalue("catalog_client")
    locations = catalog_client._get_storage_locations()
    aliases = [location.alias for location in locations.locations]
    assert aliases == sorted(set(aliases))
    assert locations.default_alias in aliases

    if not remote:
        assert locations.default_alias == "default"
        storage = request.getfixturevalue("local_storage")
        assert aliases == sorted(storage)
        for location in locations.locations:
            assert location.display_name is None
            assert location.region == "local"
            assert storage[location.alias].samefile(location.bucket_name)
            assert location.prefix is None
            assert not location.read_only
        return

    assert asdict(locations) == {
        "locations": [
            {
                "alias": "archive",
                "display_name": "Read-only archive",
                "region": "eu-west-1",
                "bucket_name": "e2e-archive",
                "prefix": "recordings",
                "read_only": True,
            },
            {
                "alias": "uploads",
                "display_name": None,
                "region": "us-east-1",
                "bucket_name": "e2e-uploads",
                "prefix": None,
                "read_only": False,
            },
        ],
        "default_alias": "uploads",
    }
