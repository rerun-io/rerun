"""
Configuration file for pytest.

`conftest.py` is where pytest looks for fixtures and other customization/extensions.
"""

from __future__ import annotations

import dataclasses
import logging
import pathlib
import platform
import re
from tempfile import TemporaryDirectory
from typing import TYPE_CHECKING

import pyarrow as pa
import pytest
import rerun as rr
from rerun.catalog import CatalogClient, TableEntry
from rerun.server import Server
from syrupy.extensions.amber import AmberSnapshotExtension

if TYPE_CHECKING:
    from collections.abc import Callable, Generator, Sequence
    from pathlib import Path

    from rerun.catalog import DatasetEntry, StorageLocation, VersionInfo
    from syrupy import SnapshotAssertion

# Marker expressions for test profiles. Each profile defines a `-m`-style expression
# that is AND-combined with user-supplied `-m` flag (if any). Local is the default profile
# if nothing's specified
PROFILES: dict[str, str] = {
    "local": "",
    "dpf-docker": "not local_only",
    "dpf-stack": "not local_only or cloud_only",
}


def pytest_addoption(parser: pytest.Parser) -> None:
    """Add custom command-line options for configuring the test server."""
    parser.addoption(
        "--rerun-db-url",
        "--redap-url",  # Legacy name, still passed by CI to released e2e images.
        action="store",
        default=None,
        help="URL of an external Rerun DB server to connect to. If not provided, Rerun DB Local will be started.",
    )
    parser.addoption(
        "--rerun-db-token",
        "--redap-token",  # Legacy name, still passed by CI to released e2e images.
        action="store",
        default=None,
        help="Authentication token for the Rerun DB server (optional).",
    )
    parser.addoption(
        "--resource-prefix",
        action="store",
        default=None,
        help="URI prefix for test resources (e.g., 's3://bucket/path/' for remote resources). "
        "If not provided, local file:// URIs to the resources directory will be used.",
    )
    parser.addoption(
        "--profile",
        action="store",
        default="local",
        choices=PROFILES.keys(),
        help="Test profile controlling which marker categories are auto-skipped. "
        "Choices: 'local' (default), 'dpf-docker' (skip local_only), "
        "'dpf-stack' (skip local_only), 'all' (skip nothing).",
    )
    parser.addoption(
        "--storage-stack-id",
        help="Check that the server reports the storage locations stack-ctl provisions for this stack id.",
    )
    parser.addoption(
        "--cloud",
        action="store",
        default=None,
        help="Cloud provider the tests are running against (e.g., 'aws', 'azure'). "
        "Used to skip cloud-specific tests like aws_only.",
    )


def pytest_configure(config: pytest.Config) -> None:
    """Register custom pytest markers."""

    config.addinivalue_line(
        "markers",
        "local_only: mark test as requiring local resources (e.g., uses RecordingStream to generate .rrd files on-the-fly)",
    )

    config.addinivalue_line(
        "markers",
        "requires_write_access_grants: runs on Rerun DB Local and dev-stack profiles",
    )

    config.addinivalue_line(
        "markers",
        "aws_only: mark test as requiring AWS (e.g., uses S3 buckets directly)",
    )

    config.addinivalue_line(
        "markers",
        "hosted_only: skip when running against Rerun DB Local (the 'local' profile)",
    )

    config.addinivalue_line(
        "markers",
        "requires_server_feature(name, …): skip unless the server advertises all named features "
        "in its version info (see `VersionResponse.features` in the protocol)",
    )

    config.addinivalue_line(
        "markers",
        "min_rerun_db_version(version): skip when running against a Rerun DB older than `version`. "
        "Ignored under the 'local' profile (Rerun DB Local is versioned on a different scheme).",
    )


def pytest_collection_modifyitems(config: pytest.Config, items: list[pytest.Item]) -> None:
    """Auto-skip tests based on the active profile and remote resource prefix."""

    # Profile-based filtering: AND-combine the profile expression with any user-supplied `-m`.
    profile_name = config.getoption("--profile")
    profile_expr = PROFILES[profile_name]
    if profile_expr:
        user_expr = config.option.markexpr
        if user_expr:
            config.option.markexpr = f"({profile_expr}) and ({user_expr})"
        else:
            config.option.markexpr = profile_expr

    # Automatically skip local-only tests when resource prefix is remote (not local file://)
    resource_prefix = config.getoption("--resource-prefix")
    is_local = resource_prefix is None or resource_prefix.startswith("file://")

    if not is_local:
        skip_marker = pytest.mark.skip(reason="Local-only test skipped when using remote resource prefix")
        for item in items:
            if "local_only" in item.keywords:
                item.add_marker(skip_marker)

    if profile_name == "local":
        skip_hosted_only = pytest.mark.skip(reason="Hosted-only test skipped against Rerun DB Local")
        for item in items:
            if "hosted_only" in item.keywords:
                item.add_marker(skip_hosted_only)

    if profile_name == "dpf-docker":
        skip_uploads = pytest.mark.skip(reason="write access grants are not configured in Docker")
        for item in items:
            if "requires_write_access_grants" in item.keywords:
                item.add_marker(skip_uploads)

    # Skip aws_only tests when not running on AWS
    cloud = config.getoption("--cloud")
    if cloud != "aws":
        reason = f"AWS-only test skipped on {cloud}" if cloud else "AWS-only test skipped (no --cloud specified)"
        skip_aws = pytest.mark.skip(reason=reason)
        for item in items:
            if "aws_only" in item.keywords:
                item.add_marker(skip_aws)


DATASET_NAME = "dataset"

# Test resources are stored locally in the e2e_redap_tests/resources directory
RESOURCES_DIR = pathlib.Path(__file__).parent / "resources"
TABLE_FILEPATH = RESOURCES_DIR / "simple_datatypes"


@pytest.fixture(scope="session")
def resource_prefix(request: pytest.FixtureRequest) -> str:
    """
    Get the URI prefix for test resources.

    By default, returns file:// URI to the local resources directory.
    Can be overridden with --resource-prefix for remote resources (e.g., s3://).
    """
    prefix = request.config.getoption("--resource-prefix")

    if prefix is None:
        # Default to local resources directory
        prefix = RESOURCES_DIR.absolute().as_uri() + "/"
    elif not prefix.endswith("/"):
        # Ensure prefix ends with trailing slash
        prefix = prefix + "/"

    return str(prefix)


@pytest.fixture(scope="session", autouse=True)
def setup_windows_tzdata() -> None:
    """
    Adds timezone data on Windows machines.

    Pyarrow requires timezone data to handle timestamps properly.
    Arrow can use the OS-provided timezone database on Mac and Linux
    but it requires this command to install tzdata for Windows.
    https://arrow.apache.org/docs/python/install.html#tzdata-on-windows
    """
    if platform.system() == "Windows":
        pa.util.download_tzdata_on_windows()


@pytest.fixture(scope="session")
def readonly_table_uri(resource_prefix: str) -> str:
    """
    Returns the URI to the read-only test table (simple_datatypes).

    Uses the resource_prefix, so it can point to local or remote (e.g., S3) resources.
    Tests should NOT write to this table.
    """
    return resource_prefix + "simple_datatypes"


@pytest.fixture(scope="session")
def catalog_client(request: pytest.FixtureRequest) -> Generator[CatalogClient, None, None]:
    """
    Return a `CatalogClient` instance connected to a test server.

    This is the core fixture that spins up a test server and returns the corresponding client. All other fixtures and
    tests should directly or indirectly depend on this.

    By default, this fixture starts a Rerun DB Local instance. If the `--rerun-db-url` option is provided, it will connect to
    the specified external server instead.

    This fixture has session scope, meaning a single server/connection is shared across all tests for better
    performance. Test isolation is maintained via the `entry_factory` fixture which uses test-specific prefixes and
    automatic cleanup.
    """
    rerun_db_url = request.config.getoption("--rerun-db-url")
    rerun_db_token = request.config.getoption("--rerun-db-token")

    if rerun_db_url:
        # Connect to an external Rerun DB server
        client = CatalogClient(url=rerun_db_url, token=rerun_db_token)
        yield client
        # No cleanup needed for external server
    else:
        with TemporaryDirectory() as storage:
            root = pathlib.Path(storage).resolve()
            (root / "archive").mkdir()
            with Server(
                host="127.0.0.1",
                storage={"default": root / "default", "upload": root / "my inbox", "scratch": root / "scratch"},
                read_only_storage={"archive": root / "archive"},
            ) as server:
                yield server.client()


def _major_minor_patch(version: str) -> tuple[int, int, int]:
    """
    Parse the first `major.minor.patch` in a version string, ignoring pre-release/build suffixes.

    Deployed servers report a bare semver or a commit hash (whatever the deployment sets as
    `EXPOSED_VERSION` — see `re_build_info::exposed_version`). Legacy servers built before the
    version was runtime-injected report a `build:0.16.0-alpha.1[ branch:… hash:…]` string, which
    this parses too — the oldest-supported Rerun DB CI leg still runs such servers.

    Raises `ValueError` if there is no version to find. Use `_server_major_minor_patch` for
    server-reported strings, which have unparsable forms.
    """
    match = re.search(r"(\d+)\.(\d+)\.(\d+)", version)
    if match is None:
        raise ValueError(f"Cannot parse version string: {version!r}")
    return int(match.group(1)), int(match.group(2)), int(match.group(3))


def _server_major_minor_patch(version: str) -> tuple[int, int, int] | None:
    """
    As `_major_minor_patch`, but returns `None` for a server that reports no version.

    A server built from a pull request reports a bare commit hash, and a server whose deployment
    never set `EXPOSED_VERSION` reports the `exposed-version-unset` sentinel; in both cases the
    version is genuinely unknown. That is not the same as a parse failure on a `min_rerun_db_version`
    argument, which is a typo in the marker and should still raise.
    """
    try:
        return _major_minor_patch(version)
    except ValueError:
        return None


@dataclasses.dataclass(frozen=True)
class StorageRoles:
    """Test servers may prefix alias names, but each role has a fixed suffix."""

    upload: StorageLocation
    scratch: StorageLocation
    archive: StorageLocation


@pytest.fixture(scope="session")
def storage_roles(catalog_client: CatalogClient) -> StorageRoles:
    """Skips when the server has no storage locations configured, as Rerun DB without a keychain reports."""
    try:
        locations = catalog_client.get_storage_locations()
    except RuntimeError as err:
        if "not configured" in str(err):
            pytest.skip(f"server has no storage locations: {err}")
        raise

    def by_suffix(suffix: str) -> StorageLocation:
        matches = [location for location in locations.locations if location.alias.endswith(suffix)]
        assert len(matches) == 1, f"Expected one alias ending in {suffix!r}, found {[loc.alias for loc in matches]}"
        return matches[0]

    return StorageRoles(upload=by_suffix("upload"), scratch=by_suffix("scratch"), archive=by_suffix("archive"))


@pytest.fixture(scope="session")
def server_version_info(catalog_client: CatalogClient) -> VersionInfo:
    """Version and feature information from the server under test (a single RPC, shared across the session)."""
    return catalog_client.version_info()


@pytest.fixture(autouse=True)
def _server_compat_gate(request: pytest.FixtureRequest) -> None:
    """
    Skip tests whose server-side requirements (features, Rerun DB version) aren't met.

    This is what makes the suite runnable against older servers (e.g. the oldest-supported Rerun DB
    compatibility leg in CI): tests exercising newer server behavior declare it via
    `@pytest.mark.requires_server_feature(…)` (preferred, mirrors the Rust client's
    `supports_feature` contract) or `@pytest.mark.min_rerun_db_version(…)` (for behavior changes
    without a feature flag). Servers that predate feature advertising return an empty feature
    list, so `requires_server_feature` degrades to a skip against them.
    """
    feature_marker = request.node.get_closest_marker("requires_server_feature")
    version_marker = request.node.get_closest_marker("min_rerun_db_version")
    if feature_marker is None and version_marker is None:
        return

    # Lazy lookup: only marked tests pay for the version RPC (and the server spin-up it implies).
    info: VersionInfo = request.getfixturevalue("server_version_info")

    if feature_marker is not None:
        missing = [feature for feature in feature_marker.args if feature not in info.features]
        if missing:
            pytest.skip(f"server does not advertise feature(s): {missing}")

    if version_marker is not None:
        min_version = version_marker.args[0]
        if _rerun_db_predates(request.config, info, min_version):
            pytest.skip(f"Rerun DB version {info.version} < required {min_version}")


def _rerun_db_predates(config: pytest.Config, info: VersionInfo, version: str) -> bool:
    """Whether the server is a Rerun DB that reports a version older than `version`."""
    # Rerun DB Local reports rerun versions (e.g. 0.36.x) while Rerun DB has its own versioning
    # scheme (e.g. 0.16.x), so a version bound is only meaningful when targeting Rerun DB.
    if config.getoption("--profile") == "local":
        return False
    server_version = _server_major_minor_patch(info.version)
    return server_version is not None and server_version < _major_minor_patch(version)


@pytest.fixture(scope="session")
def rerun_db_predates(request: pytest.FixtureRequest, server_version_info: VersionInfo) -> Callable[[str], bool]:
    """
    Tell whether the server is a Rerun DB older than a version, as `min_rerun_db_version` decides it.

    For a test that expects something else from an older Rerun DB, where the marker would skip it.
    """

    def predates(version: str) -> bool:
        return _rerun_db_predates(request.config, server_version_info, version)

    return predates


class EntryFactory:
    """
    Factory for creating catalog entries with automatic cleanup.

    Mirrors the CatalogClient API for entry creation methods but adds automatic resource naming and cleanup.
    """

    def __init__(self, client: CatalogClient, prefix: str) -> None:
        self._client = client
        self._prefix = prefix
        self._created_entries: list[DatasetEntry | TableEntry] = []

    @property
    def client(self) -> CatalogClient:
        """Underlying `CatalogClient` instance."""
        return self._client

    @property
    def prefix(self) -> str:
        """Prefix used for entries created by this factory."""
        return self._prefix

    def apply_prefix(self, name: str) -> str:
        """
        Apply prefix to a name, handling qualified names (A.B.C format).

        For qualified names like "catalog.schema.table" or "schema.table",the prefix is applied only to the last
        component (the table name).
        """
        if not self._prefix:
            return name

        parts = name.split(".")
        parts[-1] = f"{self._prefix}{parts[-1]}"
        return ".".join(parts)

    def create_dataset(self, name: str) -> DatasetEntry:
        """Create a dataset with automatic cleanup. Mirrors CatalogClient.create_dataset()."""
        prefixed_name = self.apply_prefix(name)
        entry = self._client.create_dataset(prefixed_name)
        self._created_entries.append(entry)
        return entry

    # TODO(RR-6671): Replace `url` with a storage location.
    def create_table(self, name: str, schema: pa.Schema, url: str | None = None) -> TableEntry:
        """Create a table with automatic cleanup. Mirrors CatalogClient.create_table()."""
        prefixed_name = self.apply_prefix(name)
        if url is None:
            entry = self._client.create_table(prefixed_name, schema)
        else:
            with pytest.warns(DeprecationWarning, match="`url` argument"):
                entry = self._client.create_table(prefixed_name, schema, url)  # ty: ignore[deprecated]
        self._created_entries.append(entry)
        return entry

    # TODO(RR-6671): Replace with whatever succeeds `CatalogClient.register_table()`.
    def register_table(self, name: str, url: str) -> TableEntry:
        """Register a table with automatic cleanup. Mirrors CatalogClient.register_table()."""
        prefixed_name = self.apply_prefix(name)
        with pytest.warns(DeprecationWarning, match="register_table"):
            entry = self._client.register_table(prefixed_name, url)  # ty: ignore[deprecated]
        self._created_entries.append(entry)
        return entry

    def cleanup(self) -> None:
        """Delete all created entries in reverse order."""
        for entry in reversed(self._created_entries):
            entry_id = entry.id
            try:
                entry.delete()
            except Exception as e:
                logging.warning("Could not delete entry %s: %s", entry_id, e)


@pytest.fixture(scope="function")
def entry_factory(catalog_client: CatalogClient, request: pytest.FixtureRequest) -> Generator[EntryFactory, None, None]:
    """
    Factory for creating catalog entries with automatic cleanup.

    Creates entries with test-specific prefixes to avoid collisions in external servers and automatically deletes them
    after the test completes.
    """

    prefix = f"{request.node.name.replace('/', '_')}_"
    factory = EntryFactory(catalog_client, prefix)
    yield factory
    factory.cleanup()


@pytest.fixture(scope="session")
def session_entry_factory(catalog_client: CatalogClient) -> Generator[EntryFactory, None, None]:
    """
    Like `entry_factory`, but shared by the whole test session.

    Use it for entries that several tests only read from, so that registration happens once. The prefix is
    session-specific to avoid collisions across test runs.
    """
    import uuid

    factory = EntryFactory(catalog_client, f"session_{uuid.uuid4().hex}_")
    yield factory
    factory.cleanup()


@pytest.fixture(scope="function")
def recording_factory(tmp_path: Path) -> Callable[[Sequence[str]], list[str]]:
    def create_recordings(recording_ids: Sequence[str]) -> list[str]:
        uris = []
        for i, recording_id in enumerate(recording_ids):
            rrd_path = tmp_path / f"recording_{i}.rrd"
            with rr.RecordingStream(f"test_recording_{i}", recording_id=recording_id) as rec:
                # log_tick is opt-in; enable it for a deterministic index column.
                rec.set_log_tick_enabled(True)
                rec.save(rrd_path)
                rec.log("points", rr.Points2D([[i, i]]))
                rec.flush()
            uris.append(rrd_path.absolute().as_uri())
        return uris

    return create_recordings


@pytest.fixture(scope="function")
def static_recording_factory(tmp_path: Path) -> Callable[[Sequence[str]], list[str]]:
    """
    Like `recording_factory`, but logs only static data.

    Asset datasets reject temporal chunks, so assets must be registered from static-only recordings.
    """

    def create_recordings(recording_ids: Sequence[str]) -> list[str]:
        uris = []
        for i, recording_id in enumerate(recording_ids):
            rrd_path = tmp_path / f"static_recording_{i}.rrd"
            with rr.RecordingStream(f"test_recording_{i}", recording_id=recording_id) as rec:
                rec.save(rrd_path)
                rec.log("points", rr.Points2D([[i, i]]), static=True)
                rec.flush()
            uris.append(rrd_path.absolute().as_uri())
        return uris

    return create_recordings


@pytest.fixture(scope="session")
def readonly_test_dataset(catalog_client: CatalogClient, resource_prefix: str) -> Generator[DatasetEntry, None, None]:
    """
    Register a read-only dataset shared across the entire test session.

    This fixture creates a single dataset that is shared by all tests for better performance, particularly when testing
    against remote servers where dataset registration is expensive. Tests should NOT write to this dataset (use
    `entry_factory` to create test-specific datasets if you need to write).

    The dataset is automatically cleaned up at the end of the test session.
    """
    import uuid

    # Generate a session-specific prefix to avoid collisions across test runs
    session_id = uuid.uuid4().hex
    dataset_name = f"session_{session_id}_{DATASET_NAME}"

    # Create the dataset directly (not using entry_factory since it's function-scoped)
    ds = catalog_client.create_dataset(dataset_name)
    handle = ds.register_prefix(resource_prefix + "dataset")

    try:
        handle.wait(timeout_secs=50)
    except Exception:
        # Attempt a cleanup just in case
        ds.delete()
        raise

    yield ds

    # Cleanup at session end
    try:
        ds.delete()
    except Exception as e:
        logging.warning("Could not delete readonly dataset %s: %s", dataset_name, e)


@dataclasses.dataclass
class PrefilledCatalog:
    factory: EntryFactory
    prefilled_dataset: DatasetEntry

    @property
    def client(self) -> CatalogClient:
        """Convenience property to access the underlying CatalogClient."""
        return self.factory.client

    def prefilled_tables(self) -> list[TableEntry]:
        """Returns a list of table entries that are prefilled in the catalog."""
        return [entry for entry in self.factory._created_entries if isinstance(entry, TableEntry)]


# TODO(ab): this feels somewhat ad hoc and should probably be replaced by dedicated local fixtures
@pytest.fixture(scope="function")
def prefilled_catalog(entry_factory: EntryFactory, readonly_table_uri: str) -> Generator[PrefilledCatalog, None, None]:
    """Sets up a catalog to server prefilled with a test dataset and tables associated to various (SQL) catalogs and schemas."""

    dataset = entry_factory.create_dataset(DATASET_NAME)
    handle = dataset.register_prefix(readonly_table_uri.rsplit("/", 1)[0] + "/dataset")
    handle.wait(timeout_secs=50)

    # Register the read-only table with different catalog/schema qualifications
    for table_name in ["simple_datatypes", "second_schema.second_table", "alternate_catalog.third_schema.third_table"]:
        entry_factory.register_table(table_name, readonly_table_uri)

    resource = PrefilledCatalog(entry_factory, dataset)
    yield resource


class RedactedIdSnapshotExtension(AmberSnapshotExtension):
    """
    Custom syrupy extension that redacts 16-byte hexadecimal IDs in snapshot output.

    This is useful for snapshot testing data that contains dynamic IDs like entry IDs
    or UUIDs that would otherwise cause snapshot mismatches on every run.
    """

    # Pattern to match 16-byte (32 character) hexadecimal strings
    _ID_PATTERN = re.compile(r"[0-9a-fA-F]{32}")

    def serialize(self, data: object, **kwargs: object) -> str:
        """Serialize data and redact any 16-byte hex IDs."""
        serialized = super().serialize(data, **kwargs)
        return self._ID_PATTERN.sub("***", serialized)


@pytest.fixture
def snapshot_redact_id(snapshot: SnapshotAssertion) -> SnapshotAssertion:
    """
    Snapshot fixture that redacts 16-byte hexadecimal IDs.

    Use this instead of `snapshot` when testing data containing dynamic IDs
    like entry IDs or UUIDs that should not affect snapshot matching.

    Example:
        def test_something(snapshot_redact_id):
            data = ["__bp_187E07A0DE3193C61d3d2ebb5a60e22b", "test"]
            assert data == snapshot_redact_id
            # Snapshot will contain: ["__bp_***", "test"]

    """
    return snapshot.use_extension(RedactedIdSnapshotExtension)
