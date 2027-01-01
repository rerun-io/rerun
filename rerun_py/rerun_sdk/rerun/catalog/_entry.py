from __future__ import annotations

from abc import ABC
from collections.abc import Sequence
from typing import TYPE_CHECKING, Any, Generic, Literal, TypeAlias, TypeVar, overload
from uuid import uuid4

import pyarrow as pa
from pyarrow import RecordBatchReader
from typing_extensions import deprecated

from rerun._python_compatibility import StrEnum
from rerun._tracing import with_tracing
from rerun_bindings import (
    ASSET_MODE_COMPONENT,
    ASSET_MODE_OPT_IN,
    ASSET_MODE_OPT_OUT,
    ASSET_PROPERTY,
    ASSET_SEGMENTS_COMPONENT,
    DatasetEntryInternal,
    DatasetSelectionInternal,
    TableEntryInternal,
    TableInsertModeInternal,
    _IndexValuesLikeInternal,
)

from . import ContentFilter, EntryId
from ._location import _resolve_storage_location
from ._registered_blueprint import (
    RegisteredBlueprint,
    _optional_registered_blueprint,
    _registered_blueprint_from_internal,
)
from ._write import _write_recording

#: Type alias for supported batch input types for TableEntry write methods.
_BatchesType: TypeAlias = (
    RecordBatchReader | pa.RecordBatch | Sequence[pa.RecordBatch] | Sequence[Sequence[pa.RecordBatch]]
)

if TYPE_CHECKING:
    from datetime import datetime, timedelta

    import datafusion
    import numpy as np
    import numpy.typing as npt

    from rerun.chunk import LazyStore, StoreEntry
    from rerun_bindings import StoreEntryInternal

    from . import (
        CatalogClient,
        ChunkIndexingPolicy,
        DatasetInfo,
        DatasetPolicyHandle,
        EntryKind,
        IndexValuesLike,
        Layer,
        RegistrationOperation,
        Schema,
        Segment,
        UnregistrationHandle,
    )
    from ._write import _ChunkSource, _EncodedSource, _WriteSource
    from ._write_operation import WriteOperation


class OnDuplicateSegmentLayer(StrEnum):
    """
    How to handle duplicate segment layers when registering recordings to a dataset.

    Attributes:
        ERROR: Raise an error if a segment layer with the same name already exists.
        SKIP: Skip the duplicate segment layer.
        REPLACE: Replace the existing segment layer with the new one.

    """

    ERROR = "error"
    SKIP = "skip"
    REPLACE = "replace"


class DatasetQueryScope(StrEnum):
    """
    Which data a dataset query reads, relative to the dataset's chunk indexing policy.

    Dataset schemas take a scope too.
    Rerun DB Local ignores the scope.

    Attributes:
        FULL: Every entity path and timeline in the dataset, indexed or not.
            On Rerun DB, data outside the policy is read from the recordings themselves, which works only for
            specific segments: filter the dataset to them first, or the query raises
            [`ChunkNotIndexedError`][rerun.catalog.ChunkNotIndexedError].
        INDEXED: Only the entity paths and timelines the dataset's chunk indexing policy indexes.
            Naming one the policy excludes raises [`ChunkNotIndexedError`][rerun.catalog.ChunkNotIndexedError].

    """

    FULL = "full"
    INDEXED = "indexed"


#: Maps the user-facing asset mode to the string stored in the `asset` property's `mode` component.
_ASSET_MODE_STR = {"opt_out": ASSET_MODE_OPT_OUT, "opt_in": ASSET_MODE_OPT_IN}

#: How many times a read-modify-write of an asset's segment list retries after losing a race.
_ASSET_PROPERTY_WRITE_ATTEMPTS = 5


def _property_column(key: str, component: str) -> str:
    """
    The column a property's component occupies, matching the segment table's naming.

    Parameters
    ----------
    key:
        The name of the property.
    component:
        The name of the component within the property.

    """
    return f"property:{key}:{component}"


# `cell` comes from `pa.Array.to_pylist()`, which is untyped.
def _first_str(cell: Any) -> str | None:  # noqa: ANN401
    """The first string of a list-wrapped property cell, or the value itself if not wrapped."""
    if cell is None:
        return None
    if isinstance(cell, (list, tuple)):
        return str(cell[0]) if cell else None
    return str(cell)


# `cell` comes from `pa.Array.to_pylist()`, which is untyped.
def _str_list(cell: Any) -> list[str]:  # noqa: ANN401
    """The strings of a list-wrapped property cell, dropping nulls."""
    if cell is None:
        return []
    if isinstance(cell, (list, tuple)):
        return [str(x) for x in cell if x is not None]
    return [str(cell)]


# TODO(RR-6367): Remove once `set_default` can no longer be passed by position.
def _name_and_set_default(name: str | None, *, set_default: bool) -> tuple[str | None, bool]:
    """
    The `name` and `set_default` arguments of `register_blueprint`.

    A `bool` in place of `name` is `set_default` passed by position, which is deprecated.

    Parameters
    ----------
    name:
        The `name` argument as passed.
    set_default:
        The `set_default` argument as passed.

    """
    if not isinstance(name, bool):
        return name, set_default

    from rerun.error_utils import _send_warning_or_raise

    _send_warning_or_raise(
        "`register_blueprint` was called with `set_default` as its second positional argument. "
        "This is deprecated, pass `set_default` as a keyword argument instead.",
        depth_to_user_code=3,
        warning_type=DeprecationWarning,
    )
    return None, name


def _store_selection(
    store: StoreEntry | tuple[str, str] | None, what: str
) -> StoreEntryInternal | tuple[str, str] | None:
    """
    The store that one data source registers, as the bindings take it.

    `what` names the argument in the error message.

    Parameters
    ----------
    store:
        A [`StoreEntry`][rerun.chunk.StoreEntry], an `(application_id, recording_id)` tuple,
        or `None` for no selection.
    what:
        The argument name to use in the error message.

    """
    from rerun.chunk import StoreEntry

    match store:
        case None:
            return None
        case StoreEntry():
            return store._internal
        case (str() as application_id, str() as recording_id):
            return (application_id, recording_id)
        case _:
            raise TypeError(
                f"{what} must be a `StoreEntry`, an `(application_id, recording_id)` tuple, or `None`, got {store!r}"
            )


def _store_selections(
    store: Sequence[StoreEntry | tuple[str, str] | None], num_uris: int
) -> list[StoreEntryInternal | tuple[str, str] | None]:
    """
    The `store` argument of `register`, as the bindings take it.

    Parameters
    ----------
    store:
        One store selection per recording URI.
    num_uris:
        The number of recording URIs, which `store` must match in length.

    """
    from rerun.chunk import StoreEntry

    if isinstance(store, (str, StoreEntry)):
        raise TypeError("`store` must be a list with one item per `recording_uri`")

    selections = [_store_selection(item, "each item of `store`") for item in store]

    if len(selections) != num_uris:
        raise ValueError("`store` must be the same length as `recording_uri`")

    return selections


InternalEntryT = TypeVar("InternalEntryT", DatasetEntryInternal, TableEntryInternal)


class Entry(ABC, Generic[InternalEntryT]):
    """An entry in the catalog."""

    __slots__ = ("_internal",)

    def __init__(self, inner: InternalEntryT) -> None:
        self._internal: InternalEntryT = inner

    def __repr__(self) -> str:
        return f"Entry({self.kind}, '{self.name}')"

    @property
    def id(self) -> EntryId:
        """The entry's id."""
        return self._internal.entry_details().id

    @property
    def name(self) -> str:
        """The entry's name."""
        return self._internal.entry_details().name

    @property
    def kind(self) -> EntryKind:
        """The entry's kind."""

        return self._internal.entry_details().kind

    @property
    def created_at(self) -> datetime:
        """The entry's creation date and time."""

        return self._internal.entry_details().created_at

    def updated_at(self) -> datetime:
        """
        Return the entry's last updated date and time.

        This queries the catalog so the timestamp stays current if the entry was
        changed after this object was created. `id`, `name`, `kind`, and
        `created_at` still read the cached snapshot from when the entry was fetched.
        """

        self._internal._refresh_entry_details()
        return self._internal.entry_details().updated_at

    @property
    def catalog(self) -> CatalogClient:
        """The catalog client that this entry belongs to."""

        from . import CatalogClient

        return CatalogClient._from_internal(self._internal.catalog())

    def delete(self) -> None:
        """Delete this entry from the catalog."""

        self._internal.delete()

    def set_name(self, name: str) -> None:
        """
        Change the name of this entry.

        **Note**: entry names must be unique within the catalog. If the new name is not unique, an error will be raised.

        Entry names must be non-empty ASCII strings of at most 180 characters.
        They may contain alphanumeric characters, underscores, hyphens, dots, colons, spaces, and brackets.

        Parameters
        ----------
        name:
            New name for the entry

        """
        self._internal.set_name(name)

    def __eq__(self, other: object) -> bool:
        """
        Compare this entry to another object.

        Supports comparison with `str` and `EntryId` to enable the following patterns:
        ```py
        "entry_name" in client.entries()
        entry_id in client.entries()
        ```
        """
        match other:
            case Entry():
                return self.id == other.id

            case str():
                return self.name == other

            case EntryId():
                return self.id == other

            case _:
                return NotImplemented

    # Make it explicit that `Entries` are view objects for which hashing cannot sensibly be implemented
    __hash__ = None  # type: ignore[assignment]


class DatasetEntry(Entry[DatasetEntryInternal]):
    """A dataset entry in the catalog."""

    @property
    def chunk_indexing_policy(self) -> ChunkIndexingPolicy | None:
        """
        The dataset's chunk indexing policy.

        This is the value from when the entry was fetched or last set through it.
        Fetch the entry again to see changes made elsewhere.
        `None` on servers that don't support chunk indexing policies.
        """
        from ._chunk_indexing_policy import ChunkIndexingPolicy

        policy = self._internal.chunk_indexing_policy()
        if policy is None:
            return None
        entity_paths, timelines = policy
        return ChunkIndexingPolicy(entity_paths=entity_paths, timelines=timelines)

    def set_chunk_indexing_policy(self, policy: ChunkIndexingPolicy | None) -> DatasetPolicyHandle:
        """
        Set which entity paths and timelines the dataset indexes.

        On Rerun DB, this re-indexes the registered segments in the background and returns
        before that finishes. Call `wait()` on the returned handle to block until it does.

        Parameters
        ----------
        policy
            The new policy. Expand wildcard entity paths with
            [`ChunkIndexingPolicy.match`][rerun.catalog.ChunkIndexingPolicy.match] first.
            `None` resets the dataset to index everything.

        """
        from ._dataset_policy_handle import DatasetPolicyHandle

        return DatasetPolicyHandle(
            self._internal.set_chunk_indexing_policy(
                None if policy is None else (policy.entity_paths, policy.timelines)
            )
        )

    @property
    def manifest_url(self) -> str:
        """Return the dataset manifest URL."""

        return self._internal.manifest_url

    # TODO(RR-5950): Remove this compatibility method after callers migrate to schema().to_arrow().
    @deprecated("DatasetEntry.arrow_schema() is deprecated. Use DatasetEntry.schema().to_arrow() instead.")
    def arrow_schema(self) -> pa.Schema:
        """Return the Arrow schema of the data contained in the dataset."""
        return self.schema().to_arrow()

    @overload
    def register_blueprint(
        self,
        uri: str,
        name: str | None = None,
        *,
        set_default: bool = True,
        storage_location: str | None = None,
    ) -> RegisteredBlueprint: ...

    # TODO(RR-6315): Remove the deprecated overload and object_store_config keyword.
    @overload
    @deprecated("object_store_config is deprecated; use storage_location instead.", category=None)
    def register_blueprint(
        self,
        uri: str,
        name: str | None = None,
        *,
        set_default: bool = True,
        object_store_config: str | None,
    ) -> RegisteredBlueprint: ...

    def register_blueprint(
        self,
        uri: str,
        name: str | None = None,
        *,
        set_default: bool = True,
        storage_location: str | None = None,
        object_store_config: str | None = None,
    ) -> RegisteredBlueprint:
        """
        Register an existing .rbl visible to the server as a recording blueprint, and return the registered blueprint.

        A recording blueprint lays out the dataset's individual recordings.
        For the dataset's segment table, use [`register_table_blueprint`][rerun.catalog.DatasetEntry.register_table_blueprint].

        By default, also set this blueprint as default.

        With `name`, the blueprint is registered under that name.
        If another blueprint has `name`, this raises `AlreadyExistsError` and leaves the registered blueprints and the default blueprint unchanged.
        Without `name`, a new blueprint has no name, and a warning is logged once per process.
        Registering the same .rbl again replaces it, renames it to `name` if `name` is given and differs, and makes it a recording blueprint.
        See [`RegisteredBlueprint.name`][rerun.catalog.RegisteredBlueprint.name] for how names work.

        The server reads the URI. To upload a local file instead, use [`write_blueprint()`][rerun.catalog.DatasetEntry.write_blueprint].

        The associated blueprint dataset is owned by this dataset for lifecycle purposes.
        Deleting this dataset also deletes the associated blueprint dataset and its storage.

        Parameters
        ----------
        uri:
            The URI of the .rbl file, as read by the server.
        name:
            The name to register the blueprint under, or `None` for no name.
            A `bool` here is taken as `set_default` passed by position, which is deprecated.
        set_default:
            Whether to also set the blueprint as the dataset's default recording blueprint.
        storage_location:
            The alias of the storage location that holds `uri`, as configured in the catalog.
            If `None`, the server infers the object store from the URI.
        object_store_config:
            The deprecated name of `storage_location`. Supplying both raises `ValueError`.

        """
        storage_location = _resolve_storage_location(storage_location, object_store_config)

        name, set_default = _name_and_set_default(name, set_default=set_default)

        blueprint = _registered_blueprint_from_internal(
            self._internal,
            self._require_blueprint_dataset()._internal.register_blueprint(
                uri, name, storage_location, kind="recording"
            ),
        )

        if set_default:
            self.set_default_blueprint(blueprint)

        return blueprint

    def register_table_blueprint(
        self,
        uri: str,
        name: str | None = None,
        *,
        set_default: bool = True,
        storage_location: str | None = None,
    ) -> RegisteredBlueprint:
        """
        Register an existing .rbl visible to the server as a table blueprint, and return the registered blueprint.

        A table blueprint lays out the dataset's segment table, configuring its columns, cards, and segment previews.
        For the dataset's individual recordings, use [`register_blueprint`][rerun.catalog.DatasetEntry.register_blueprint].

        By default, also set this blueprint as the default segment table blueprint.

        With `name`, the blueprint is registered under that name.
        If another blueprint has `name`, this raises `AlreadyExistsError` and leaves the registered blueprints and the default blueprints unchanged.
        Without `name`, a new blueprint has no name, and a warning is logged once per process.
        Registering the same .rbl again replaces it, renames it to `name` if `name` is given and differs, and makes it a table blueprint.
        See [`RegisteredBlueprint.name`][rerun.catalog.RegisteredBlueprint.name] for how names work.

        The URI is read by the server; this method does not upload a local file.
        See [Configure table layouts and segment previews](https://rerun.com/docs/visualize/browse-datasets#configure-table-layouts-and-segment-previews)
        for examples of saving and registering table blueprints with local or remote storage.

        The associated blueprint dataset is owned by this dataset for lifecycle purposes.
        Deleting this dataset also deletes the associated blueprint dataset and its storage.

        Parameters
        ----------
        uri:
            The URI of the .rbl file, as read by the server.
        name:
            The name to register the blueprint under, or `None` for no name.
        set_default:
            Whether to also set the blueprint as the dataset's default segment table blueprint.
        storage_location:
            The alias of the storage location that holds `uri`, as configured in the catalog.
            If `None`, the server infers the object store from the URI.

        """

        blueprint = _registered_blueprint_from_internal(
            self._internal,
            self._require_blueprint_dataset()._internal.register_blueprint(uri, name, storage_location, kind="table"),
        )

        if set_default:
            self.set_default_segment_table_blueprint(blueprint)

        return blueprint

    def blueprints(self) -> list[RegisteredBlueprint]:
        """Lists all blueprints currently registered with this dataset, oldest registration first."""

        blueprint_dataset = self._internal.blueprint_dataset()
        if blueprint_dataset is None:
            return []
        else:
            return [
                _registered_blueprint_from_internal(self._internal, blueprint)
                for blueprint in blueprint_dataset.blueprints()
            ]

    def get_blueprint_by_name(self, name: str) -> RegisteredBlueprint | None:
        """
        Return the blueprint of this dataset with this name, or `None` if no blueprint has it.

        Rename the returned blueprint with [`RegisteredBlueprint.rename`][rerun.catalog.RegisteredBlueprint.rename].
        """

        blueprint_dataset = self._internal.blueprint_dataset()
        if blueprint_dataset is None:
            return None
        else:
            return _optional_registered_blueprint(self._internal, blueprint_dataset.blueprint_by_name(name))

    def set_default_blueprint(self, blueprint: RegisteredBlueprint | None) -> None:
        """Set an already-registered blueprint as default for this dataset, or clear the default with `None`."""

        self._internal.set_default_blueprint(None if blueprint is None else blueprint.id, kind="recording")

    def default_blueprint(self) -> RegisteredBlueprint | None:
        """
        Return the default blueprint, or `None` if none is set.

        This doesn't check that the blueprint is registered, and an unregistered one comes back without a name.
        """

        return _optional_registered_blueprint(self._internal, self._internal.default_blueprint(kind="recording"))

    def set_default_segment_table_blueprint(self, blueprint: RegisteredBlueprint | None) -> None:
        """Set an already-registered blueprint as the default segment table blueprint for this dataset, or clear it with `None`."""

        self._internal.set_default_blueprint(None if blueprint is None else blueprint.id, kind="table")

    def default_segment_table_blueprint(self) -> RegisteredBlueprint | None:
        """
        Return the default segment table blueprint, or `None` if none is set.

        This doesn't check that the blueprint is registered, and an unregistered one comes back without a name.
        """

        return _optional_registered_blueprint(self._internal, self._internal.default_blueprint(kind="table"))

    def _require_blueprint_dataset(self) -> DatasetEntry:
        blueprint_dataset = self.blueprint_dataset()
        if blueprint_dataset is None:
            raise LookupError("a blueprint dataset is not configured for this dataset")
        return blueprint_dataset

    def blueprint_dataset(self) -> DatasetEntry | None:
        """
        The associated blueprint dataset, if any.

        The associated blueprint dataset is owned by this dataset for lifecycle purposes.
        Deleting this dataset also deletes the associated blueprint dataset and its storage.
        """

        ds = self._internal.blueprint_dataset()
        return None if ds is None else DatasetEntry(ds)

    def assets(self) -> list[str]:
        """Lists all assets currently registered with this dataset."""

        asset_dataset = self.asset_dataset()
        if asset_dataset is None:
            return []
        else:
            return asset_dataset.segment_ids()

    @overload
    def register_asset(
        self,
        uri: str,
        *,
        mode: Literal["opt_out", "opt_in"] = "opt_out",
        segments: Sequence[str] | None = None,
        storage_location: str | None = None,
    ) -> str: ...

    # TODO(RR-6315): Remove the deprecated overload and object_store_config keyword.
    @overload
    @deprecated("object_store_config is deprecated; use storage_location instead.", category=None)
    def register_asset(
        self,
        uri: str,
        *,
        mode: Literal["opt_out", "opt_in"] = "opt_out",
        segments: Sequence[str] | None = None,
        object_store_config: str | None,
    ) -> str: ...

    def register_asset(
        self,
        uri: str,
        *,
        mode: Literal["opt_out", "opt_in"] = "opt_out",
        segments: Sequence[str] | None = None,
        storage_location: str | None = None,
        object_store_config: str | None = None,
    ) -> str:
        """
        Register an existing .rrd visible to the server as an asset.

        To upload a local file instead, use [`write_asset()`][rerun.catalog.DatasetEntry.write_asset].
        Asset datasets hold a small set of static blobs shared across a dataset's segments,
        so they are kept deliberately small. The server enforces a few limits on the .rrd you register:

        * it must contain only static data, temporal chunks are rejected,
        * each asset segment must stay under a per-segment size limit,
        * the asset dataset may only hold a limited number of segments.

        An asset defines which segments it applies to. The default `mode="opt_out"` applies the asset
        to every segment except those in `segments`. `mode="opt_in"` applies it only to the segments
        in `segments`.

        Change which segments an asset applies to later with
        [`add_segments_to_asset`][rerun.catalog.DatasetEntry.add_segments_to_asset] and
        [`remove_segments_from_asset`][rerun.catalog.DatasetEntry.remove_segments_from_asset].

        Parameters
        ----------
        uri:
            The URI of the .rrd file to register. It must be visible to the server.

        mode:
            The default `"opt_out"` applies the asset to every segment except those in `segments`.
            `"opt_in"` applies it only to the segments in `segments`.

        segments:
            The segment ids the mode applies to. Defaults to empty, so an `"opt_out"` asset applies
            to every segment and an `"opt_in"` asset applies to none.

        storage_location:
            The alias of the storage location that holds the data, as configured in the catalog.
            If `None`, the server infers the object store from the URL.

        object_store_config:
            Deprecated name of `storage_location`. Supplying both raises `ValueError`.

        Returns
        -------
        str
            The segment id of the registered asset.

        """
        storage_location = _resolve_storage_location(storage_location, object_store_config)

        self._internal._ensure_asset_dataset()
        asset_dataset = self.asset_dataset()
        if asset_dataset is None:
            raise LookupError("an asset dataset is not configured for this dataset")

        segment_id = (
            asset_dataset
            .register([uri], on_duplicate=OnDuplicateSegmentLayer.REPLACE, storage_location=storage_location)
            .wait()
            .segment_ids[0]
        )

        asset_dataset._write_asset_property(segment_id, mode=_ASSET_MODE_STR[mode], segments=list(segments or []))

        return segment_id

    def unregister_asset(self, segment_id: str) -> None:
        """
        Unregister a previously registered asset.

        Blocks until the unregistration completes, mirroring
        [`register_asset`][rerun.catalog.DatasetEntry.register_asset].

        Unregistering an asset that doesn't exist is a no-op.

        The asset's properties, such as the segments it applies to, stay stored. Call [`delete_segment_properties`][rerun.catalog.DatasetEntry.delete_segment_properties]
        on the [`asset_dataset`][rerun.catalog.DatasetEntry.asset_dataset] to delete them.

        Parameters
        ----------
        segment_id:
            The segment id of the asset to unregister, as returned by [`register_asset`][rerun.catalog.DatasetEntry.register_asset].

        """

        asset_dataset = self.asset_dataset()

        if asset_dataset is None:
            # No asset dataset means no assets were ever registered, so there is nothing to drop.
            return

        asset_dataset.unregister(segments_to_drop=[segment_id], layers_to_drop=[]).wait()

    def add_segments_to_asset(self, asset_segment_id: str, segments: Sequence[str]) -> None:
        """
        Make an asset apply to `segments`, on top of the segments it already applies to.

        The asset keeps its mode, which decides how this is stored: an `"opt_in"` asset lists the
        segments it applies to, so they are added to its list, while an `"opt_out"` asset lists the
        ones it skips, so they are dropped from its list.
        See [`register_asset`][rerun.catalog.DatasetEntry.register_asset].

        Parameters
        ----------
        asset_segment_id:
            The segment id of the asset, as returned by [`register_asset`][rerun.catalog.DatasetEntry.register_asset].

        segments:
            The segment ids the asset should apply to. Naming one it already applies to is a no-op.

        """

        self._set_asset_applies_to(asset_segment_id, segments, applies=True)

    def remove_segments_from_asset(self, asset_segment_id: str, segments: Sequence[str]) -> None:
        """
        Stop an asset from applying to `segments`, leaving the rest of its coverage alone.

        The inverse of [`add_segments_to_asset`][rerun.catalog.DatasetEntry.add_segments_to_asset].
        Naming a segment the asset already skips is a no-op.

        Parameters
        ----------
        asset_segment_id:
            The segment id of the asset, as returned by [`register_asset`][rerun.catalog.DatasetEntry.register_asset].

        segments:
            The segment ids the asset should no longer apply to.

        """

        self._set_asset_applies_to(asset_segment_id, segments, applies=False)

    @with_tracing("DatasetEntry.assets_for_segment")
    def assets_for_segment(self, segment_id: str) -> list[str]:
        """
        Return the asset segments that apply to `segment_id`.

        Filters this dataset's asset dataset by each asset's mode and segment list. An `"opt_out"`
        asset applies to every segment except those in its list, while an `"opt_in"` asset applies
        only to the segments in its list.
        See [`register_asset`][rerun.catalog.DatasetEntry.register_asset].

        Parameters
        ----------
        segment_id:
            The segment to resolve assets for.

        Returns
        -------
        list[str]
            The segment ids of the applicable assets, within this dataset's asset dataset.

        """

        return self._internal.assets_for_segment(segment_id)

    def _set_asset_applies_to(self, asset_segment_id: str, segments: Sequence[str], *, applies: bool) -> None:
        """
        Edit an asset's segment list so it applies, or stops applying, to `segments`.

        A read-modify-write: the stored list is read, the edit applied, and the result written back
        gated on the revision that was read. A concurrent edit invalidates that revision, so the
        write is retried from the read.

        Parameters
        ----------
        asset_segment_id:
            The segment of the asset dataset that holds the asset.
        segments:
            The segments of this dataset to edit.
        applies:
            `True` to make the asset apply to `segments`, `False` to make it stop applying.

        """

        asset_dataset = self.asset_dataset()
        if asset_dataset is None:
            raise LookupError("an asset dataset is not configured for this dataset")

        for attempt in range(_ASSET_PROPERTY_WRITE_ATTEMPTS):
            mode, current, revision = asset_dataset._read_asset_property(asset_segment_id)

            # An `"opt_in"` asset lists the segments it applies to and an `"opt_out"` asset lists the
            # ones it skips, so the mode decides which way the list moves.
            if applies == (mode == ASSET_MODE_OPT_IN):
                updated = list(dict.fromkeys([*current, *segments]))
            else:
                drop = set(segments)
                updated = [segment for segment in current if segment not in drop]

            if updated == current:
                return

            try:
                asset_dataset._write_asset_property(
                    asset_segment_id, mode=mode, segments=updated, expected_revision=revision
                )
                return
            except RuntimeError:
                # The bindings report a lost revision gate and a plain server failure as the same
                # `RuntimeError`, so the stored revision is what tells them apart. A moved revision
                # means someone else wrote first, so the list this was computed from is stale and the
                # edit can be redone on top of theirs. An unchanged revision means the write itself
                # failed, and the error is raised.
                _, _, stored_revision = asset_dataset._read_asset_property(asset_segment_id)
                if stored_revision == revision or attempt == _ASSET_PROPERTY_WRITE_ATTEMPTS - 1:
                    raise

    def _read_asset_property(self, asset_segment_id: str) -> tuple[str, list[str], int]:
        """
        Read an asset's mode, segment list, and property revision.

        Returns opt-out with an empty list at revision `0` when the asset holds no `asset` property,
        so an asset registered without one resolves to applying to every segment.
        """

        stored = self._internal.get_segment_properties(asset_segment_id)
        if stored is None:
            return ASSET_MODE_OPT_OUT, [], 0

        batch, revision = stored
        names = set(batch.schema.names)
        mode_column = _property_column(ASSET_PROPERTY, ASSET_MODE_COMPONENT)
        segments_column = _property_column(ASSET_PROPERTY, ASSET_SEGMENTS_COMPONENT)

        mode = _first_str(batch.column(mode_column).to_pylist()[0]) if mode_column in names else None
        segments = _str_list(batch.column(segments_column).to_pylist()[0]) if segments_column in names else []
        return (mode or ASSET_MODE_OPT_OUT), segments, revision

    def _write_asset_property(
        self,
        asset_segment_id: str,
        *,
        mode: str,
        segments: Sequence[str],
        expected_revision: int | None = None,
    ) -> None:
        """
        Write the `asset` property of one of this asset dataset's segments.

        This says which segments the asset applies to without touching the asset's data. Properties
        live outside the segment's layers, so the write is a single request.

        With `expected_revision` set the write only lands if the stored revision matches, and raises
        otherwise. `0` means "only if the asset has no properties yet".

        Parameters
        ----------
        asset_segment_id:
            The segment of this asset dataset that holds the asset.
        mode:
            The asset mode: `"opt_in"` if `segments` lists the segments it applies to,
            `"opt_out"` if `segments` lists the segments it skips.
        segments:
            The segment IDs of the parent dataset that the mode refers to.
        expected_revision:
            The property revision the write is gated on, or `None` to write unconditionally.

        """

        properties = pa.RecordBatch.from_arrays(
            [
                pa.array([[mode]], type=pa.list_(pa.utf8())),
                pa.array([list(segments)], type=pa.list_(pa.utf8())),
            ],
            names=[
                _property_column(ASSET_PROPERTY, ASSET_MODE_COMPONENT),
                _property_column(ASSET_PROPERTY, ASSET_SEGMENTS_COMPONENT),
            ],
        )

        self._internal.set_segment_properties(asset_segment_id, properties, expected_revision)

    def asset_dataset(self) -> DatasetEntry | None:
        """
        The associated asset dataset, if any.

        The associated asset dataset is owned by this dataset for lifecycle purposes.
        Deleting this dataset also deletes the associated asset dataset and its storage.
        """

        ds = self._internal.asset_dataset()
        return None if ds is None else DatasetEntry(ds)

    def schema(self, *, scope: DatasetQueryScope = DatasetQueryScope.FULL) -> Schema:
        """Return the schema of the data contained in the dataset, for the given `scope`."""
        from ._schema import Schema

        return Schema(self._internal.schema(scope=scope))

    @with_tracing("DatasetEntry.info")
    def info(self) -> DatasetInfo:
        """
        Return an overview of the dataset: segments, size, layers, timelines, contents, and properties.

        This fetches the schema and scans a few columns of the segment table.
        It reads no recording data, and its output grows with the number of layers and timelines, not segments.
        """
        from ._dataset_info import _dataset_info_from_internal

        return _dataset_info_from_internal(self._internal.info())

    @with_tracing("DatasetEntry.segment_ids")
    def segment_ids(self) -> list[str]:
        """Returns a list of segment IDs for the dataset."""

        return self._internal.segment_ids()

    def segment_table(
        self,
        join_meta: TableEntry | datafusion.DataFrame | None = None,
        join_key: str = "rerun_segment_id",
    ) -> datafusion.DataFrame:
        """
        Return the segment table as a DataFusion DataFrame.

        The segment table contains metadata about each segment in the dataset,
        including segment IDs, layer names, storage URLs, and size information.
        For one row for each layer of each segment, use [`manifest`][rerun.catalog.DatasetEntry.manifest].

        Parameters
        ----------
        join_meta
            Optional metadata table or DataFrame to join with the segment table.
            If a `TableEntry` is provided, it will be converted to a DataFrame
            using `reader()`.
        join_key
            The column name to use for joining, defaults to "rerun_segment_id".
            Both the segment table and `join_meta` must contain this column.

        Returns
        -------
        datafusion.DataFrame
            The segment metadata table, optionally joined with `join_meta`.

        """
        segment_table_df = self._internal.segment_table()

        if join_meta is not None:
            if isinstance(join_meta, TableEntry):
                join_meta = join_meta.reader()

            if join_key not in segment_table_df.schema().names:
                raise ValueError(f"Dataset segment table must contain join_key column '{join_key}'.")
            if join_key not in join_meta.schema().names:
                raise ValueError(f"join_meta must contain join_key column '{join_key}'.")

            meta_join_key = join_key + "_meta"
            join_meta = join_meta.with_column_renamed(join_key, meta_join_key)

            return segment_table_df.join(
                join_meta,
                left_on=join_key,
                right_on=meta_join_key,
                how="left",
            ).drop(meta_join_key)

        return segment_table_df

    def manifest(self) -> datafusion.DataFrame:
        """
        Return the dataset manifest as a DataFusion DataFrame.

        The manifest has one row for each layer of each segment, so a layer that three segments have takes three rows.
        For one row per segment, use [`segment_table`][rerun.catalog.DatasetEntry.segment_table].
        Layers whose registration failed are not listed.

        The manifest has these columns:

        - `rerun_segment_id` (string): the segment the layer belongs to.
        - `rerun_layer_name` (string): the name of the layer.
        - `rerun_storage_url` (string): where the layer's recording is stored.
        - `rerun_storage_location` (string): the alias of the storage location that holds the layer's recording,
          as the server recorded it when the layer was registered.
          Null if it recorded none.
          Servers older than Rerun 0.48 or Rerun DB 0.22 have no such column.
        - `rerun_registration_time` (timestamp): when the layer was first registered.
        - `rerun_last_updated_at` (timestamp): when the layer was last changed.
        - `rerun_num_chunks` (unsigned integer): the number of chunks in the layer.
        - `rerun_size_bytes` (unsigned integer): the size of the layer's recording, in bytes.
        - `rerun_schema_sha256` (32 bytes of binary): the SHA-256 hash that identifies the layer's schema.
          Two layers with the same hash have the same schema.
        - `property:*`: the properties recorded in the layer, one column per property.
        - `<timeline>:start` and `<timeline>:end`: the range the layer covers on that timeline.
          Both are null if the layer has no data on the timeline.

        Column selections are sent to the server, as are equality and `in_list` filters on `rerun_segment_id`
        and `rerun_layer_name`, so on a large dataset select the columns you need before collecting:

        ```python
        from datafusion import col

        schema_ids = (
            dataset.manifest()
            .filter(col("rerun_layer_name") == "base")
            .select("rerun_segment_id", "rerun_schema_sha256")
        )
        ```
        """

        from datafusion import col

        # TODO(RR-6731): Drop the status filter once the manifest no longer lists failed registrations.
        return (
            self._internal
            .manifest()
            .filter(col("rerun_registration_status") == "done")
            .drop("rerun_registration_status", "rerun_layer_type")
        )

    def _manifest(self, *, include_diagnostic_data: bool = False) -> datafusion.DataFrame:
        """
        Return the dataset manifest, with every row and column the server sends if `include_diagnostic_data`.

        Intended for internal and debugging use only.
        """

        # TODO(RR-6731): Remove once registration failures are reported by the registration itself.
        if include_diagnostic_data:
            return self._internal.manifest()

        return self.manifest()

    def segment_url(  # noqa: PLR0917
        self,
        segment_id: str,
        timeline: str | None = None,
        start: datetime | timedelta | int | None = None,
        end: datetime | timedelta | int | None = None,
    ) -> str:
        """
        Return the URL for the given segment.

        Parameters
        ----------
        segment_id: str
            The ID of the segment to get the URL for.

        timeline: str | None
            The name of the timeline to display.

        start: int | datetime | timedelta | None
            The start selected time for the segment.
            Integer for ticks, datetime/nanoseconds for timestamps, or timedelta for durations.

        end: int | datetime | timedelta | None
            The end selected time for the segment.
            Integer for ticks, datetime/nanoseconds for timestamps, or timedelta for durations.
            If omitted, no time range selection is emitted (only the `#when` cursor).

        Examples
        --------
        # With ticks
        >>> start_tick, end_time = 0, 10
        >>> dataset.segment_url("some_id", "log_tick", start_tick, end_time)

        # With timestamps
        >>> start_time, end_time = datetime.now() - timedelta(seconds=4), datetime.now()
        >>> dataset.segment_url("some_id", "real_time", start_time, end_time)

        Returns
        -------
        str
            The URL for the given segment.

        """

        return self._internal.segment_url(segment_id, timeline, start, end)

    @overload
    def write_segments(
        self,
        source: _EncodedSource,
        *,
        storage_prefix: str | None = None,
        storage_location: str | None = None,
        layer_name: str = "base",
        segment_id: str | None = None,
        store: StoreEntry | tuple[str, str] | None = None,
        optimize: bool = True,
        on_duplicate: OnDuplicateSegmentLayer = OnDuplicateSegmentLayer.ERROR,
    ) -> WriteOperation: ...

    @overload
    def write_segments(
        self,
        source: _ChunkSource,
        *,
        storage_prefix: str | None = None,
        storage_location: str | None = None,
        layer_name: str = "base",
        segment_id: str,
        optimize: bool = True,
        on_duplicate: OnDuplicateSegmentLayer = OnDuplicateSegmentLayer.ERROR,
    ) -> WriteOperation: ...

    @with_tracing("DatasetEntry.write_segments")
    def write_segments(
        self,
        source: _WriteSource,
        *,
        storage_prefix: str | None = None,
        storage_location: str | None = None,
        layer_name: str = "base",
        segment_id: str | None = None,
        store: StoreEntry | tuple[str, str] | None = None,
        optimize: bool = True,
        on_duplicate: OnDuplicateSegmentLayer = OnDuplicateSegmentLayer.ERROR,
    ) -> WriteOperation:
        """
        Upload a recording or finite chunk source and register it as a dataset segment.

        On a blueprint dataset, a file registers its blueprint instead of its recording.
        If a file contains several recordings, the first is registered unless you pass `store`.
        [`register()`][rerun.catalog.DatasetEntry.register] explains how each server handles multi-recording files.
        To add a layer from a segment handle, use [`Segment.write_layer()`][rerun.catalog.Segment.write_layer].

        Parameters
        ----------
        source:
            A local path, file contents, binary reader, iterable of bytes, `Chunk`, iterable of chunks,
            or `LazyChunkStream`. Chunk sources require `segment_id` and are consumed before return.
            Keep a file passed by path unchanged until the write finishes. Readers start at their current
            position and are not closed. Encoded data is buffered in memory.

        storage_prefix:
            Optional prefix for the generated file name, such as `"robot-01/runs"`, under `__files__` in the storage location.

        storage_location:
            Alias of the writable location to upload to. Omit it to use the server default.

        layer_name:
            Layer to register the recording in. Defaults to `"base"`.

        segment_id:
            Required for chunk sources. For encoded files, override the recording ID; this requires server support.
            See [`register()`][rerun.catalog.DatasetEntry.register] for file and SDK requirements.

        store:
            The recording of an encoded file to register, instead of the first: a
            [`StoreEntry`][rerun.chunk.StoreEntry] or an `(application_id, recording_id)` tuple.
            Chunk sources do not accept it.
            With `optimize=False`, the requirements of `store` in
            [`register()`][rerun.catalog.DatasetEntry.register] apply.
            `wait()` raises `ValueError` if the file does not contain that recording, or if a `StoreEntry` is of
            another kind than the dataset holds.

        optimize:
            Merge and split chunks for object storage before uploading, as `rerun rrd optimize` does.
            For a file, only one recording is uploaded, the first unless `store` names another, without its
            metadata or other stores.
            To optimize a file without a footer, run `rerun rrd migrate <path>` first.
            `False` uploads a file unchanged and preserves the chunk boundaries of a chunk source.

        on_duplicate:
            What to do if the segment already has this layer. As in [`register()`][rerun.catalog.DatasetEntry.register],
            the default is `OnDuplicateSegmentLayer.ERROR`. Call `wait()` to see whether registration succeeded.

        """
        return _write_recording(
            self,
            source,
            storage_prefix=storage_prefix,
            kind="segment",
            optimize=optimize,
            storage_location=storage_location,
            layer_name=layer_name,
            on_duplicate=on_duplicate,
            segment_id=segment_id,
            store=store,
        )

    @overload
    def write_blueprint(
        self,
        source: _EncodedSource,
        *,
        storage_prefix: str | None = None,
        name: str | None = None,
        set_default: bool = False,
        storage_location: str | None = None,
        store: StoreEntry | tuple[str, str] | None = None,
        optimize: bool = False,
    ) -> WriteOperation: ...

    @overload
    def write_blueprint(
        self,
        source: _ChunkSource,
        *,
        storage_prefix: str | None = None,
        name: str | None = None,
        set_default: bool = False,
        storage_location: str | None = None,
        optimize: bool = False,
    ) -> WriteOperation: ...

    @with_tracing("DatasetEntry.write_blueprint")
    def write_blueprint(
        self,
        source: _WriteSource,
        *,
        storage_prefix: str | None = None,
        name: str | None = None,
        set_default: bool = False,
        storage_location: str | None = None,
        store: StoreEntry | tuple[str, str] | None = None,
        optimize: bool = False,
    ) -> WriteOperation:
        """
        Upload an RBL to the associated blueprint dataset.

        If a file contains several blueprints, the first is registered unless you pass `store`.
        Each write registers a new blueprint ID, even when the file has been uploaded before.
        Call `wait()` to mark the blueprint as a recording blueprint and apply the name or default.

        Parameters
        ----------
        source:
            A local path, file contents, binary reader, iterable of bytes, `Chunk`, iterable of chunks,
            or `LazyChunkStream`. Chunk sources are consumed before return.
            Keep a file passed by path unchanged until the write finishes. Readers start at their current
            position and are not closed. Encoded data is buffered in memory.

        storage_prefix:
            Optional prefix for the generated file name, such as `"robot-01/runs"`, under `__files__` in the storage location.

        name:
            Name to assign after registration. Requires exactly one registered blueprint.

        set_default:
            Make this the default layout for recordings. Requires exactly one registered blueprint.
            Unlike [`register_blueprint()`][rerun.catalog.DatasetEntry.register_blueprint], this leaves the default
            unchanged unless you pass `set_default=True`.

        storage_location:
            Alias of the writable location to upload to. Omit it to use the server default.

        store:
            The blueprint of an encoded file to register, instead of the first, as in
            [`write_segments()`][rerun.catalog.DatasetEntry.write_segments]. A tuple names a blueprint.
            `optimize` is `False` by default here, so the server requirements of `optimize=False` apply unless
            you set `optimize=True`.

        optimize:
            Merge and split chunks for object storage before uploading, as `rerun rrd optimize` does.
            For a file, only one blueprint is uploaded, the first unless `store` names another, without its
            metadata or other stores.
            To optimize a file without a footer, run `rerun rrd migrate <path>` first.
            `False` (the default) uploads a file unchanged and preserves the chunk boundaries of a chunk source.

        """

        # TODO(RR-6578): Set the kind, name and default as part of the write instead of in `wait()`.
        def configure(segment_ids: list[str]) -> None:
            if (name is not None or set_default) and len(segment_ids) != 1:
                raise ValueError("Naming or selecting a default requires exactly one registered blueprint")
            blueprint_dataset = self._require_blueprint_dataset()
            for blueprint_id in segment_ids:
                blueprint_dataset._internal.mark_recording_blueprint(blueprint_id, name)
            if set_default:
                self._internal.set_default_blueprint(segment_ids[0], kind="recording")

        return _write_recording(
            self,
            source,
            storage_prefix=storage_prefix,
            kind="blueprint",
            optimize=optimize,
            segment_id=str(uuid4()),
            store=store,
            storage_location=storage_location,
            layer_name="base",
            on_duplicate=OnDuplicateSegmentLayer.ERROR,
            configure=configure,
        )

    @overload
    def write_asset(
        self,
        source: _EncodedSource,
        name: str,
        *,
        storage_prefix: str | None = None,
        mode: Literal["opt_out", "opt_in"] | None = None,
        segments: Sequence[str] | None = None,
        storage_location: str | None = None,
        store: StoreEntry | tuple[str, str] | None = None,
        optimize: bool = True,
        on_duplicate: OnDuplicateSegmentLayer = OnDuplicateSegmentLayer.ERROR,
    ) -> WriteOperation: ...

    @overload
    def write_asset(
        self,
        source: _ChunkSource,
        name: str,
        *,
        storage_prefix: str | None = None,
        mode: Literal["opt_out", "opt_in"] | None = None,
        segments: Sequence[str] | None = None,
        storage_location: str | None = None,
        optimize: bool = True,
        on_duplicate: OnDuplicateSegmentLayer = OnDuplicateSegmentLayer.ERROR,
    ) -> WriteOperation: ...

    @with_tracing("DatasetEntry.write_asset")
    def write_asset(
        self,
        source: _WriteSource,
        name: str,
        *,
        storage_prefix: str | None = None,
        mode: Literal["opt_out", "opt_in"] | None = None,
        segments: Sequence[str] | None = None,
        storage_location: str | None = None,
        store: StoreEntry | tuple[str, str] | None = None,
        optimize: bool = True,
        on_duplicate: OnDuplicateSegmentLayer = OnDuplicateSegmentLayer.ERROR,
    ) -> WriteOperation:
        """
        Upload an RRD to the associated asset dataset.

        The asset is registered under `name`, regardless of the recording ID in the source.
        If a file contains several recordings, the first is registered unless you pass `store`.
        Call `wait()` to apply the requested coverage after registration. Until then, a new asset applies to all segments.
        See [`register_asset()`][rerun.catalog.DatasetEntry.register_asset] for the static-data and size limits.

        Parameters
        ----------
        source:
            A local path, file contents, binary reader, iterable of bytes, `Chunk`, iterable of chunks,
            or `LazyChunkStream`. Chunk sources are consumed before return.
            Keep a file passed by path unchanged until the write finishes. Readers start at their current
            position and are not closed. Encoded data is buffered in memory.

        name:
            Asset ID used for registration and segment coverage.

        storage_prefix:
            Optional prefix for the generated file name, such as `"robot-01/runs"`, under `__files__` in the storage location.

        mode:
            `"opt_out"` applies the asset to every segment except those in `segments`.
            `"opt_in"` applies it only to the segments in `segments`.
            If both `mode` and `segments` are omitted, existing coverage is preserved; new assets apply to every segment.

        segments:
            Segment IDs to include or exclude. With `mode` but no `segments`, the list is empty.
            With `segments` but no `mode`, the listed segments are excluded.

        storage_location:
            Alias of the writable location to upload to. Omit it to use the server default.

        store:
            The recording of an encoded file to register, instead of the first, as in
            [`write_segments()`][rerun.catalog.DatasetEntry.write_segments].

        optimize:
            Merge and split chunks for object storage before uploading, as `rerun rrd optimize` does.
            For a file, only one recording is uploaded, the first unless `store` names another, without its
            metadata or other stores.
            To optimize a file without a footer, run `rerun rrd migrate <path>` first.
            `False` uploads a file unchanged and preserves the chunk boundaries of a chunk source.

        on_duplicate:
            What to do if an asset with this name already exists. As in [`register()`][rerun.catalog.DatasetEntry.register],
            the default is `OnDuplicateSegmentLayer.ERROR`. Call `wait()` to see whether registration succeeded.

        """
        if mode is not None and mode not in _ASSET_MODE_STR:
            raise ValueError(f"Invalid asset coverage mode: {mode!r}")
        if isinstance(segments, str):
            raise TypeError("segments must be a sequence of segment IDs, not a string")
        if not name or not isinstance(name, str):
            raise ValueError("asset name must be a non-empty string")
        coverage_segments = list(segments) if segments is not None else []
        self._internal._ensure_asset_dataset()

        # TODO(RR-6578): Set the coverage as part of the write instead of in `wait()`.
        def configure(segment_ids: list[str]) -> None:
            asset_dataset = self.asset_dataset()
            if asset_dataset is None:
                raise LookupError("an asset dataset is not configured for this dataset")
            for asset_id in segment_ids:
                asset_dataset._write_asset_property(
                    asset_id, mode=_ASSET_MODE_STR[mode or "opt_out"], segments=coverage_segments
                )

        return _write_recording(
            self,
            source,
            storage_prefix=storage_prefix,
            kind="asset",
            optimize=optimize,
            segment_id=name,
            store=store,
            storage_location=storage_location,
            layer_name="base",
            on_duplicate=on_duplicate,
            configure=configure if mode is not None or segments is not None else None,
        )

    @overload
    def register(
        self,
        recording_uri: list[str],
        *,
        layer_name: str | Sequence[str] = "base",
        segment_id: list[str] | None = None,
        store: Sequence[StoreEntry | tuple[str, str] | None] | None = None,
        on_duplicate: OnDuplicateSegmentLayer = OnDuplicateSegmentLayer.ERROR,
        storage_location: str | None = None,
    ) -> RegistrationOperation: ...

    # TODO(RR-6315): Remove the deprecated overload and object_store_config keyword.
    @overload
    @deprecated("object_store_config is deprecated; use storage_location instead.", category=None)
    def register(
        self,
        recording_uri: list[str],
        *,
        layer_name: str | Sequence[str] = "base",
        segment_id: list[str] | None = None,
        store: Sequence[StoreEntry | tuple[str, str] | None] | None = None,
        on_duplicate: OnDuplicateSegmentLayer = OnDuplicateSegmentLayer.ERROR,
        object_store_config: str | None,
    ) -> RegistrationOperation: ...

    @with_tracing("DatasetEntry.register")
    def register(
        self,
        # NOTE: this can't be Sequence[str], because `str` IS a `Sequence[str]`, and we would thus get no helpful typechecking
        recording_uri: list[str],
        *,
        layer_name: str | Sequence[str] = "base",
        segment_id: list[str] | None = None,
        store: Sequence[StoreEntry | tuple[str, str] | None] | None = None,
        on_duplicate: OnDuplicateSegmentLayer = OnDuplicateSegmentLayer.ERROR,
        storage_location: str | None = None,
        object_store_config: str | None = None,
    ) -> RegistrationOperation:
        """
        Register recordings from URIs the server can read.

        To upload a local file instead, use [`write_segments()`][rerun.catalog.DatasetEntry.write_segments].

        A recording's ID becomes its segment ID unless you pass `segment_id`.
        If a file contains several recordings, the server registers the first unless you pass `store`.

        Prefer batching many URIs into a single `register` call rather than calling
        `register` repeatedly in a loop, which is much slower.

        Parameters
        ----------
        recording_uri:
            The URIs of the RRDs to register, as a sequence of strings.

        layer_name:
            The layer(s) to which the recordings will be registered to.
            Can be a single layer name (applied to all recordings) or a sequence of layer names
            (must match the length of `recording_uri`).
            Defaults to `"base"`.

        segment_id:
            One segment ID per URI, in the same order.
            The same recording may be registered under several segment IDs, for example to add one layer to many
            segments.
            Requires Rerun server 0.44 or Rerun DB 0.21 or later. If you use this option, SDKs and Viewers
            older than 0.44 can no longer read the dataset.

        store:
            One recording per URI, in the same order: the recording to register from that file, instead of the first.
            Each item is a [`StoreEntry`][rerun.chunk.StoreEntry] from
            [`RrdReader.recordings()`][rerun.chunk.RrdReader.recordings], an `(application_id, recording_id)` tuple,
            or `None` for the first recording written to the file, which `RrdReader` does not always list first.
            In a blueprint dataset, the items name blueprints instead.
            To register several recordings of one file, repeat its URI. Recordings that share a recording ID need
            distinct `segment_id`s.
            If a file does not contain the recording you name, its registration fails with `ValueError`, raised by
            this call or by `wait()` depending on the server.
            Requires Rerun DB Local 0.45 or Rerun DB 0.21 or later. If you use this option with Rerun DB, SDKs and
            Viewers older than 0.44 can no longer read the dataset.

        on_duplicate:
            How to handle a segment layer that already exists in the dataset.
            Defaults to `OnDuplicateSegmentLayer.ERROR`, which fails that segment's registration; the failure is
            reported by `wait()`, and the other segments in the call still register. Servers older than Rerun 0.41
            and Rerun DB 0.20 reject the whole call with `AlreadyExistsError` instead.

        storage_location:
            The alias of the storage location that holds the data, as configured in the catalog.
            If `None`, the server infers the object store from the URL.

        object_store_config:
            Deprecated name of `storage_location`. Supplying both raises `ValueError`.

        Returns
        -------
        RegistrationOperation
            A handle to track and wait on the registration tasks.

        Examples
        --------
        Register an existing recording using a named location:

        ```python
        dataset.register(["s3://recordings/run.rrd"], storage_location="robot-storage").wait()
        ```

        Register every recording of an RRD that holds several:

        ```python
        recordings = rr.chunk.RrdReader("/data/recordings.rrd").recordings()
        dataset.register(["file:///data/recordings.rrd"] * len(recordings), store=recordings).wait()
        ```

        """

        from ._registration_handle import RegistrationOperation

        # One extra frame for the `@with_tracing` wrapper.
        storage_location = _resolve_storage_location(storage_location, object_store_config, stacklevel=4)

        if isinstance(recording_uri, str):
            raise TypeError("recording_uri must be a sequence of URIs, not a single string")
        recording_uris = list(recording_uri)

        if isinstance(layer_name, str):
            layer_names = [layer_name] * len(recording_uris)
        else:
            layer_names = list(layer_name)
            if len(layer_names) != len(recording_uris):
                raise ValueError("`layer_name` must be the same length as `recording_uri`")

        segment_ids: list[str] | None = None
        if segment_id is not None:
            if isinstance(segment_id, str):
                raise TypeError("`segment_id` must be a list of strings, one per `recording_uri`")
            segment_ids = list(segment_id)
            if len(segment_ids) != len(recording_uris):
                raise ValueError("`segment_id` must be the same length as `recording_uri`")

        stores = _store_selections(store, len(recording_uris)) if store is not None else None

        return RegistrationOperation(
            self._internal.register(
                recording_uris,
                recording_layers=layer_names,
                on_duplicate=on_duplicate,
                segment_ids=segment_ids,
                stores=stores,
                storage_location=storage_location,
            )
        )

    @with_tracing("DatasetEntry.unregister")
    def unregister(
        self,
        *,
        segments_to_drop: str | Sequence[str],
        layers_to_drop: str | Sequence[str],
        force: bool = False,
    ) -> UnregistrationHandle:
        """
        Unregisters segments and layers from the dataset.

        Excluding IO errors, this will always succeed as long the target dataset exists.
        Corollary: unregistering data that doesn't exist is a no-op.

        This method acts as a *product* filter:
        * empty `segments_to_drop` + empty `layers_to_drop`: invalid argument error
        * empty `segments_to_drop` + non-empty `layers_to_drop`: remove specified layers for *all* segments
        * non-empty `segments_to_drop` + empty `layers_to_drop`: remove *all* layers for specified segments
        * non-empty `segments_to_drop` + non-empty `layers_to_drop`: delete *all* specified layers for *all* specified segments

        Segment properties stay stored, even for segments that lose all their layers.
        Use [`delete_segment_properties`][rerun.catalog.DatasetEntry.delete_segment_properties] to delete them.

        Parameters
        ----------
        segments_to_drop: list[str]
            The segment IDs to drop. All of them if empty.
            The final filter will be the *outer product* of this and `layers_to_drop`.

        layers_to_drop: list[str]
            The layer names to drop. All of them if empty.
            The final filter will be the *outer product* of this and `segments_to_drop`.

        force: bool
            If true, deletion will go through regardless of the segments/layers' current statuses.
            This is only useful in the very specific, catatrophic scenario where the contents of the
            task queue were lost and some tasks are now stuck in `status=pending` forever.
            Do not use this unless you know exactly what you're doing.

        """
        if isinstance(segments_to_drop, str):
            segments_to_drop = [segments_to_drop]
        else:
            segments_to_drop = list(segments_to_drop)

        if isinstance(layers_to_drop, str):
            layers_to_drop = [layers_to_drop]
        else:
            layers_to_drop = list(layers_to_drop)

        from ._unregistration_handle import UnregistrationHandle

        return UnregistrationHandle(
            self._internal.unregister(segments_to_drop=segments_to_drop, layers_to_drop=layers_to_drop, force=force)
        )

    @with_tracing("DatasetEntry.delete_segment_properties")
    def delete_segment_properties(self, segment_ids: str | Sequence[str]) -> None:
        """
        Delete the properties of the given segments.

        Deleting properties a segment doesn't have is a no-op.

        Parameters
        ----------
        segment_ids: list[str]
            The segment IDs whose properties to delete.

        """
        if isinstance(segment_ids, str):
            segment_ids = [segment_ids]

        self._internal.delete_segment_properties(list(segment_ids))

    @overload
    def register_prefix(
        self,
        recordings_prefix: str,
        layer_name: str | None = None,
        on_duplicate: OnDuplicateSegmentLayer = OnDuplicateSegmentLayer.ERROR,
        *,
        storage_location: str | None = None,
    ) -> RegistrationOperation: ...

    # TODO(RR-6315): Remove the deprecated overload and object_store_config keyword.
    @overload
    @deprecated("object_store_config is deprecated; use storage_location instead.", category=None)
    def register_prefix(
        self,
        recordings_prefix: str,
        layer_name: str | None = None,
        on_duplicate: OnDuplicateSegmentLayer = OnDuplicateSegmentLayer.ERROR,
        *,
        object_store_config: str | None,
    ) -> RegistrationOperation: ...

    def register_prefix(
        self,
        recordings_prefix: str,
        layer_name: str | None = None,
        on_duplicate: OnDuplicateSegmentLayer = OnDuplicateSegmentLayer.ERROR,
        *,
        storage_location: str | None = None,
        object_store_config: str | None = None,
    ) -> RegistrationOperation:
        """
        Register all RRDs under a given prefix to the dataset and return a handle to track progress.

        A prefix is a directory-like path in an object store (e.g. an S3 bucket or ABS container).
        All RRDs that are recursively found under the given prefix will be registered to the dataset.

        This method initiates the registration of the recordings to the dataset, and returns
        a handle that can be used to wait for completion or iterate over results.

        Parameters
        ----------
        recordings_prefix: str
            The prefix under which to register all RRDs.

        layer_name: Optional[str]
            The layer to which the recordings will be registered to.
            If `None`, this defaults to `"base"`.

        on_duplicate:
            How to handle a segment layer that already exists in the dataset.
            Defaults to `OnDuplicateSegmentLayer.ERROR`, which fails that segment's registration; the failure is
            reported by `wait()`, and the other segments in the call still register. Servers older than Rerun 0.41
            and Rerun DB 0.20 reject the whole call with `AlreadyExistsError` instead.

        storage_location:
            The alias of the storage location that holds the data, as configured in the catalog.
            If `None`, the server infers the object store from the URL.

        object_store_config:
            Deprecated name of `storage_location`. Supplying both raises `ValueError`.

        Returns
        -------
        A handle to track and wait on the registration tasks.

        """
        from ._registration_handle import RegistrationOperation

        storage_location = _resolve_storage_location(storage_location, object_store_config)

        if layer_name is None:
            layer_name = "base"

        return RegistrationOperation(
            self._internal.register_prefix(
                recordings_prefix, layer_name, on_duplicate, storage_location=storage_location
            )
        )

    @with_tracing("DatasetEntry.layer")
    def layer(self, name: str) -> Layer:
        """
        Check that a layer exists on the server and return a lightweight handle.

        A layer exists while at least one segment contains it.
        Raises `ValueError` if the layer name is invalid or does not exist.
        """
        from ._layer import Layer

        return Layer(self._internal.layer(name))

    @with_tracing("DatasetEntry.segment")
    def segment(self, segment_id: str) -> Segment:
        """
        Check that a segment exists on the server and return a lightweight handle.

        Raises [`NotFoundError`][rerun.catalog.NotFoundError] if the segment or dataset does not exist.

        Parameters
        ----------
        segment_id:
            The segment ID within this dataset.

        """
        from ._segment import Segment

        return Segment(self._internal.segment(segment_id))

    def segment_store(self, segment_id: str, *, include_assets: bool = True) -> LazyStore:
        """
        Open a remote segment as a [`LazyStore`][rerun.chunk.LazyStore].

        The manifest is fetched immediately; chunk data is loaded on demand
        via [`LazyStore.stream`][rerun.chunk.LazyStore.stream]. To fully
        materialize into a [`ChunkStore`][rerun.chunk.ChunkStore], call
        `lazy.stream().collect()`.

        Parameters
        ----------
        segment_id:
            The segment to open.
        include_assets:
            Whether the assets registered for this dataset are part of the store.
            Their manifests are fetched alongside the segment's own, which costs one
            request to list the assets and one for each of their manifests.

        """
        from rerun.chunk import LazyStore

        return LazyStore(self._internal.segment_store(segment_id, include_assets=include_assets))

    @with_tracing("DatasetEntry.filter_segments")
    def filter_segments(self, segment_ids: str | Sequence[str] | datafusion.DataFrame) -> DatasetSelection:
        """
        Return a new DatasetSelection filtered to the given segment IDs.

        Parameters
        ----------
        segment_ids
            A segment ID string, a list of segment ID strings, or a DataFusion DataFrame
            with a column named 'rerun_segment_id'. When passing a DataFrame,
            if there are additional columns, they will be ignored.

        Returns
        -------
        DatasetSelection
            A new selection filtered to the given segments.

        Examples
        --------
        ```python
        # Filter to a single segment
        selection = dataset.filter_segments("recording_0")

        # Filter to specific segments
        selection = dataset.filter_segments(["recording_0", "recording_1"])

        # Filter using a DataFrame
        good_segments = segment_table.filter(col("property:episode:success")[0])
        selection = dataset.filter_segments(good_segments)

        # Read data from the filtered selection
        df = selection.reader(index="timeline")
        ```

        """

        import datafusion

        if isinstance(segment_ids, str):
            segment_ids = [segment_ids]
        elif isinstance(segment_ids, datafusion.DataFrame):
            segment_ids = segment_ids.select("rerun_segment_id").to_pydict()["rerun_segment_id"]

        return DatasetSelection(self._internal.filter_segments(list(segment_ids)))

    @with_tracing("DatasetEntry.filter_contents")
    def filter_contents(self, exprs: ContentFilter | str | Sequence[str]) -> DatasetSelection:
        """
        Return a new DatasetSelection filtered to the given entity paths.

        Entity path expressions support wildcards:
        - `"/points/**"` matches all entities under /points
        - `"-/text/**"` excludes all entities under /text

        See [entity path filters](https://rerun.com/docs/data-model/entities#entity-path-filters) for the full syntax.

        Calling `filter_contents()` again on the result narrows it further: an entity is kept only if every
        call's expressions select it. To combine includes and excludes, pass them in a single call.

        Parameters
        ----------
        exprs:
            A `ContentFilter` built with the fluent builder API, an entity path expression, or list of entity
            path expressions. Passing `[]` results in filtering out all contents.

        Returns
        -------
        DatasetSelection
            A new selection filtered to the matching entity paths.

        Examples
        --------
        ```python
        # Filter to a single entity path
        selection = dataset.filter_contents("/points/**")
        selection = dataset.filter_contents(
            ContentFilter.nothing()
            .include("/points/**")
        )

        # Filter to specific entity paths
        selection = dataset.filter_contents(["/points/**"])

        # Exclude certain paths
        selection = dataset.filter_contents(["/points/**", "-/text/**"])
        selection = dataset.filter_contents(
            ContentFilter.nothing()
            .include("/points", subtree=True)
            .exclude("/text/**")
        )

        # Chain with segment filters
        selection = dataset.filter_segments(["recording_0"]).filter_contents("/points/**")
        ```

        """
        if isinstance(exprs, ContentFilter):
            exprs = exprs.to_exprs()
        elif isinstance(exprs, str):
            exprs = [exprs]

        return DatasetSelection(self._internal.filter_contents(list(exprs)))

    def reader(
        self,
        index: str | None,
        *,
        include_semantically_empty_columns: bool = False,
        include_tombstone_columns: bool = False,
        fill_latest_at: bool = False,
        using_index_values: dict[str, IndexValuesLike] | datafusion.DataFrame | IndexValuesLike | None = None,
        scope: DatasetQueryScope = DatasetQueryScope.FULL,
    ) -> datafusion.DataFrame:
        """
        Create a reader over this dataset.

        Returns a DataFusion DataFrame.

        Server side filters
        -------------------

        The returned DataFrame supports server side filtering for both `rerun_segment_id`
        and the index (timeline) column, which can greatly improve performance. For
        example, the following filters will effectively be handled by the Rerun server.

        ```python
        dataset.reader(index="real_time").filter(col("rerun_segment_id") == "aabbccddee")
        dataset.reader(index="real_time").filter(col("real_time") == "1234567890")
        dataset.reader(index="real_time").filter(
            (col("rerun_segment_id") == "aabbccddee") & (col("real_time") == "1234567890")
        )
        ```

        Parameters
        ----------
        index
            The index (timeline) to use for the query.
            Pass `None` to read only static data.
            The reader leaves out properties for every index unless the contents include `/__properties/**`,
            for example with `ContentFilter.include_properties()`.
        include_semantically_empty_columns
            Whether to include columns that are semantically empty.
        include_tombstone_columns
            Whether to include tombstone columns.
        fill_latest_at
            Whether to fill null values with the latest valid data.
        using_index_values
            Index values at which to **resample** data.

            When specified, this argument changes the way rows are returned. Instead
            of returning the rows that exist in the data, one row is returned per
            `(segment, index_value)` pair you provide. If the segment has no row at
            that index value, nulls are returned — or the latest prior value if
            `fill_latest_at=True` (which is typically what you want for resampling).

            Don't use this argument for plain index slicing — use a DataFusion filter
            on the index column instead. For example:

            ```python
            from datafusion import col, lit

            # All rows in a time window.
            ds.reader(index="real_time").filter(
                (col("real_time") >= lit(t0)) & (col("real_time") <= lit(t1))
            )
            ```

            This argument accepts the following shapes:
            - **plain array**: each value is applied only to the segments whose
              index range covers it. A segment returns no row for a value before
              its first or after its last index value, even with
              `fill_latest_at=True`. A segment that covers none of the values
              returns no rows at all.
            - **dict**: keys are segment IDs, values are per-segment index values
              to sample at. The values are used as given, including those outside
              the segment's index range.
            - **DataFrame**: must have `rerun_segment_id` and index columns;
              treated as a per-segment value list, like the dict form.

            !!! note
                The plain array form requires a scan of the segment table to
                map values to the segments whose index range covers them. On
                datasets with many segments this can be expensive. Prefer the
                dict or DataFrame form when the per-segment values are already
                known on the client side.

            !!! note
                Unknown segment IDs are silently ignored — they contribute no
                rows to the result. Validate client-side if you need to catch
                unknown segment IDs.
        scope
            Which data the query reads. See [`DatasetQueryScope`][rerun.catalog.DatasetQueryScope].

        Returns
        -------
        datafusion.DataFrame
            A DataFusion DataFrame.

        """

        return self.filter_contents(["/**"]).reader(
            index=index,
            include_semantically_empty_columns=include_semantically_empty_columns,
            include_tombstone_columns=include_tombstone_columns,
            fill_latest_at=fill_latest_at,
            using_index_values=using_index_values,
            scope=scope,
        )

    def do_maintenance(
        self,
        *,
        optimize_indexes: bool = False,
        retrain_indexes: bool = False,
        compact_fragments: bool = False,
        cleanup_before: datetime | None = None,
        unsafe_allow_recent_cleanup: bool = False,
    ) -> None:
        """
        Perform maintenance tasks on the datasets.

        Parameters
        ----------
        optimize_indexes:
            Incrementally update the dataset's indexes: newly ingested data is folded into each
            index as the server's consolidation policy dictates.
        retrain_indexes:
            Fully consolidate every index, ignoring the server's segment-count threshold that
            normally bounds how often indexes are merged — the manual drain lever for
            accumulated index segments and deferred index-remap debt. Implies
            `optimize_indexes`.
        compact_fragments:
            Rewrite small or fragmented storage fragments into denser ones.
        cleanup_before:
            If set, delete unreferenced storage versions older than this timestamp.
        unsafe_allow_recent_cleanup:
            Allow `cleanup_before` timestamps more recent than the server's safety margin.
            ⚠️ Improper use will lead to data loss.

        """
        return self._internal.do_maintenance(
            optimize_indexes, retrain_indexes, compact_fragments, cleanup_before, unsafe_allow_recent_cleanup
        )

    @with_tracing("DatasetEntry.get_index_ranges")
    def get_index_ranges(self) -> datafusion.DataFrame:
        """Returns the range bounds of all indexes per segment."""
        selection = self.filter_contents(["/**"])
        return selection.get_index_ranges()


class DatasetSelection:
    """
    A selection of a dataset in the catalog: the dataset plus segment and content filters.

    A `DatasetSelection` provides lazy filtering over a dataset's segments and entity paths.
    Filters are composed lazily and only applied when data is actually read.

    Create a `DatasetSelection` by calling `filter_segments()` or `filter_contents()` on a
    `DatasetEntry`.

    Examples
    --------
    ```python
    # Filter to specific segments
    selection = dataset.filter_segments(["recording_0", "recording_1"])

    # Filter to specific entity paths
    selection = dataset.filter_contents(["/points/**"])

    # Chain filters
    selection = dataset.filter_segments(["recording_0"]).filter_contents(["/points/**"])

    # Read data
    df = selection.reader(index="timeline")
    ```

    """

    def __init__(self, internal: DatasetSelectionInternal) -> None:
        """
        Create a new DatasetSelection wrapper.

        Parameters
        ----------
        internal:
            The internal Rust-side DatasetSelection object.

        """
        self._internal = internal

    @property
    def dataset(self) -> DatasetEntry:
        return DatasetEntry(self._internal.dataset)

    def schema(self, *, scope: DatasetQueryScope = DatasetQueryScope.FULL) -> Schema:
        """
        Return the filtered schema for this selection.

        The schema covers only the selected segments, and reflects any content filters applied to the selection.
        A segment filter requires a server running Rerun 0.41 or Rerun DB 0.20 or later.
        Use `selection.dataset.schema()` for the schema of the whole dataset.

        Parameters
        ----------
        scope
            Which data the schema covers. See [`DatasetQueryScope`][rerun.catalog.DatasetQueryScope].

        Returns
        -------
        Schema
            The filtered schema.

        """
        from ._schema import Schema

        return Schema(self._internal.schema(scope=scope))

    def arrow_schema(self, *, scope: DatasetQueryScope = DatasetQueryScope.FULL) -> pa.Schema:
        """
        Return the filtered Arrow schema for this selection.

        Parameters
        ----------
        scope
            Which data the schema covers. See [`DatasetQueryScope`][rerun.catalog.DatasetQueryScope].

        Returns
        -------
        pa.Schema
            The filtered Arrow schema.

        """
        return self._internal.arrow_schema(scope=scope)

    @with_tracing("DatasetSelection.info")
    def info(self) -> DatasetInfo:
        """
        Return an overview of this selection: segments, size, layers, timelines, contents, and properties.

        This fetches schemas and scans a few columns of the segment table.
        It reads no recording data.
        A segment filter requires a server running Rerun 0.41 or Rerun DB 0.20 or later.
        """
        from ._dataset_info import _dataset_info_from_internal

        return _dataset_info_from_internal(self._internal.info())

    @with_tracing("DatasetSelection.segment_ids")
    def segment_ids(self) -> list[str]:
        """
        Return the segment IDs for this selection.

        If segment filters have been applied, only matching segments are returned.

        Returns
        -------
        list[str]
            The list of segment IDs.

        """
        return self._internal.segment_ids()

    def segment_table(
        self,
        join_meta: TableEntry | datafusion.DataFrame | None = None,
        join_key: str = "rerun_segment_id",
    ) -> datafusion.DataFrame:
        """
        Return the segment table as a DataFusion DataFrame.

        The segment table contains metadata about each segment in the dataset,
        including segment IDs, layer names, storage URLs, and size information.

        Only segments matching this selection's filters are included.

        Parameters
        ----------
        join_meta
            Optional metadata table or DataFrame to join with the segment table.
            If a `TableEntry` is provided, it will be converted to a DataFrame
            using `reader()`.
        join_key
            The column name to use for joining, defaults to "rerun_segment_id".
            Both the segment table and `join_meta` must contain this column.

        Returns
        -------
        datafusion.DataFrame
            The segment metadata table, optionally joined with `join_meta`.

        """
        segment_table_df = self.dataset.segment_table(join_meta, join_key)

        filtered_segment_ids = self._internal.filtered_segment_ids
        if filtered_segment_ids is not None:
            from datafusion import col, functions as F, literal

            segment_table_df = segment_table_df.filter(
                F.in_list(col("rerun_segment_id"), [literal(seg) for seg in filtered_segment_ids])
            )

        return segment_table_df

    def reader(
        self,
        index: str | None,
        *,
        include_semantically_empty_columns: bool = False,
        include_tombstone_columns: bool = False,
        using_index_values: dict[str, IndexValuesLike] | datafusion.DataFrame | IndexValuesLike | None = None,
        fill_latest_at: bool = False,
        scope: DatasetQueryScope = DatasetQueryScope.FULL,
    ) -> datafusion.DataFrame:
        """
        Create a reader over this DatasetSelection.

        Returns a DataFusion DataFrame.

        Server side filters
        -------------------

        The returned DataFrame supports server side filtering for both `rerun_segment_id`
        and the index (timeline) column, which can greatly improve performance. For
        example, the following filters will effectively be handled by the Rerun server.

        ```python
        dataset.reader(index="real_time").filter(col("rerun_segment_id") == "aabbccddee")
        dataset.reader(index="real_time").filter(col("real_time") == "1234567890")
        dataset.reader(index="real_time").filter(
            (col("rerun_segment_id") == "aabbccddee") & (col("real_time") == "1234567890")
        )
        ```

        Parameters
        ----------
        index
            The index (timeline) to use for the query.
            Pass `None` to read only static data.
            The reader leaves out properties for every index unless the contents include `/__properties/**`,
            for example with `ContentFilter.include_properties()`.
        include_semantically_empty_columns
            Whether to include columns that are semantically empty.
        include_tombstone_columns
            Whether to include tombstone columns.
        using_index_values
            Index values at which to **resample** data.

            When specified, this argument changes the way rows are returned. Instead
            of returning the rows that exist in the data, one row is returned per
            `(segment, index_value)` pair you provide. If the segment has no row at
            that index value, nulls are returned — or the latest prior value if
            `fill_latest_at=True` (which is typically what you want for resampling).

            Don't use this argument for plain index slicing — use a DataFusion filter
            on the index column instead. For example:

            ```python
            from datafusion import col, lit

            # All rows in a time window.
            ds.reader(index="real_time").filter(
                (col("real_time") >= lit(t0)) & (col("real_time") <= lit(t1))
            )
            ```

            This argument accepts the following shapes:
            - **plain array**: each value is applied only to the segments whose
              index range covers it. A segment returns no row for a value before
              its first or after its last index value, even with
              `fill_latest_at=True`. A segment that covers none of the values
              returns no rows at all.
            - **dict**: keys are segment IDs, values are per-segment index values
              to sample at. The values are used as given, including those outside
              the segment's index range.
            - **DataFrame**: must have `rerun_segment_id` and index columns;
              treated as a per-segment value list, like the dict form.

            !!! note
                The plain array form requires a scan of the segment table to
                map values to the segments whose index range covers them. On
                datasets with many segments this can be expensive. Prefer the
                dict or DataFrame form when the per-segment values are already
                known on the client side.

            !!! note
                Unknown segment IDs are silently ignored — they contribute no
                rows to the result. Validate client-side if you need to catch
                unknown segment IDs.
        fill_latest_at
            Whether to fill null values with the latest valid data.
        scope
            Which data the query reads. See [`DatasetQueryScope`][rerun.catalog.DatasetQueryScope].

        Returns
        -------
        A DataFusion DataFrame.

        """
        selection, index_values_dict = self._resolve_using_index_values(index, using_index_values)

        return selection.reader(
            index=index,
            include_semantically_empty_columns=include_semantically_empty_columns,
            include_tombstone_columns=include_tombstone_columns,
            fill_latest_at=fill_latest_at,
            using_index_values=index_values_dict,
            scope=scope,
        )

    def read_arrow(
        self,
        index: str | None,
        *,
        include_semantically_empty_columns: bool = False,
        include_tombstone_columns: bool = False,
        using_index_values: dict[str, IndexValuesLike] | datafusion.DataFrame | IndexValuesLike | None = None,
        fill_latest_at: bool = False,
    ) -> pa.RecordBatchReader:
        """
        Read this DatasetSelection as a stream of Arrow record batches.

        Rows are ordered by `rerun_segment_id` ascending, then by `index` ascending within
        each segment.
        This is not a global chronological order across segments.
        The order of rows with equal `(rerun_segment_id, index)` is unspecified.

        The returned reader is single-pass.
        Use `read_all()` on it to collect the full result into a `pyarrow.Table`.

        Parameters
        ----------
        index
            The index (timeline) to order by within each segment.
            Pass `None` to read only static data, ordered by segment.
        include_semantically_empty_columns
            Whether to include columns that are semantically empty.
        include_tombstone_columns
            Whether to include tombstone columns.
        using_index_values
            Index values at which to resample data.
            Same semantics as in [`DatasetSelection.reader`][rerun.catalog.DatasetSelection.reader].
        fill_latest_at
            Whether to fill null values with the latest valid data.

        Returns
        -------
        pa.RecordBatchReader
            A single-pass reader over the ordered record batches.

        """
        selection, index_values_dict = self._resolve_using_index_values(index, using_index_values)

        return selection.read_arrow(
            index=index,
            include_semantically_empty_columns=include_semantically_empty_columns,
            include_tombstone_columns=include_tombstone_columns,
            fill_latest_at=fill_latest_at,
            using_index_values=index_values_dict,
        )

    def _resolve_using_index_values(
        self,
        index: str | None,
        using_index_values: dict[str, IndexValuesLike] | datafusion.DataFrame | IndexValuesLike | None,
    ) -> tuple[DatasetSelectionInternal, dict[str, IndexValuesLike] | None]:
        import datafusion as dfn

        index_values_dict = None
        match using_index_values:
            case None:
                pass

            case df if isinstance(df, dfn.DataFrame):
                index_values_dict = self._dataframe_to_index_values_dict(df, index)

            case dict() as d:
                index_values_dict = d

            case _ as index_vals:
                # Scalar IndexValuesLike: restrict to segments whose range covers each value
                if index is None:
                    raise ValueError("index must be provided when using_index_values is specified")
                try:
                    values = _IndexValuesLikeInternal(index_vals).to_index_values()
                except TypeError as err:
                    raise TypeError(
                        "using_index_values must be index values, a dict of segment ID to index values, "
                        f"or a datafusion.DataFrame with 'rerun_segment_id' and '{index}' columns: {err}"
                    ) from err
                df = self._map_index_values_to_ranges(index, values)
                index_values_dict = self._dataframe_to_index_values_dict(df, index)

        if index_values_dict is not None:
            return self._internal.filter_segments(list(index_values_dict.keys())), index_values_dict

        return self._internal, None

    @with_tracing("DatasetSelection.filter_segments")
    def filter_segments(self, segment_ids: str | Sequence[str] | datafusion.DataFrame) -> DatasetSelection:
        """
        Return a new DatasetSelection filtered to the given segment IDs.

        Parameters
        ----------
        segment_ids
            A segment ID string, a list of segment ID strings, or a DataFusion DataFrame
            with a column named 'rerun_segment_id'. When passing a DataFrame,
            if there are additional columns, they will be ignored.

        Returns
        -------
        DatasetSelection
            A new selection filtered to the given segments.

        Examples
        --------
        ```python
        # Filter to a single segment
        selection = dataset.filter_segments("recording_0")

        # Filter to specific segments
        selection = dataset.filter_segments(["recording_0", "recording_1"])

        # Filter using a DataFrame
        good_segments = segment_table.filter(col("property:episode:success")[0])
        selection = dataset.filter_segments(good_segments)

        # Read data from the filtered selection
        df = selection.reader(index="timeline")
        ```

        """

        import datafusion

        if isinstance(segment_ids, str):
            segment_ids = [segment_ids]
        elif isinstance(segment_ids, datafusion.DataFrame):
            segment_ids = segment_ids.select("rerun_segment_id").to_pydict()["rerun_segment_id"]

        return DatasetSelection(self._internal.filter_segments(list(segment_ids)))

    @with_tracing("DatasetSelection.filter_contents")
    def filter_contents(self, exprs: ContentFilter | str | Sequence[str]) -> DatasetSelection:
        """
        Return a new DatasetSelection filtered to the given entity paths.

        Entity path expressions support wildcards:
        - `"/points/**"` matches all entities under /points
        - `"-/text/**"` excludes all entities under /text

        See [entity path filters](https://rerun.com/docs/data-model/entities#entity-path-filters) for the full syntax.

        Calling `filter_contents()` again on the result narrows it further: an entity is kept only if every
        call's expressions select it. To combine includes and excludes, pass them in a single call.

        Parameters
        ----------
        exprs:
            A `ContentFilter` built with the fluent builder API, an entity path expression, or list of entity
            path expressions. Passing `[]` results in filtering out all contents.

        Returns
        -------
        DatasetSelection
            A new selection filtered to the matching entity paths.

        Examples
        --------
        ```python
        # Filter to a single entity path
        selection = dataset.filter_contents("/points/**")

        # Filter to specific entity paths
        selection = dataset.filter_contents(["/points/**"])

        # Exclude certain paths
        selection = dataset.filter_contents(["/points/**", "-/text/**"])

        # Using ContentFilter builder
        selection = dataset.filter_contents(
            ContentFilter.everything()
            .exclude("/robot/raw/**")
            .include("/robot/raw/i_need_this")
        )

        # Chain with segment filters
        selection = dataset.filter_segments(["recording_0"]).filter_contents("/points/**")
        ```

        """
        if isinstance(exprs, ContentFilter):
            exprs = exprs.to_exprs()
        elif isinstance(exprs, str):
            exprs = [exprs]

        return DatasetSelection(self._internal.filter_contents(list(exprs)))

    def __repr__(self) -> str:
        """Return a string representation of the DatasetSelection."""

        dataset_str = str(self.dataset)

        filter_segment_ids = self._internal.filtered_segment_ids
        if filter_segment_ids is not None:
            segment_str = f"{len(filter_segment_ids)} segments"
        else:
            segment_str = "all segments"

        content_filters = self._internal.content_filters
        if content_filters:
            content_str = f"content_filters={content_filters!r}"
        else:
            content_str = "no content filter"

        return f"DatasetSelection({dataset_str}, {segment_str}, {content_str})"

    @with_tracing("DatasetSelection.get_index_ranges")
    def get_index_ranges(self) -> datafusion.DataFrame:
        """Returns the range bounds of all indexes per segment."""
        exprs = ["rerun_segment_id"]
        for index_col in self.dataset.schema().index_columns():
            exprs.extend((f"{index_col.name}:start", f"{index_col.name}:end"))

        return self.segment_table().select(*exprs)

    def _map_index_values_to_ranges(self, index: str, values: npt.NDArray[np.int64]) -> datafusion.DataFrame:
        """
        Filter index values to only those within the range of some segment.

        Joins the requested values against per-segment index ranges so that
        each value is only associated with segments that actually cover it.

        Note: this queries the segment table via get_index_ranges(), which is
        more expensive than the previous approach of broadcasting values to all
        segments. The tradeoff is correctness: segments whose range does not
        cover a requested value will no longer receive it.

        Parameters
        ----------
        index:
            The name of the index (timeline) the values belong to.
        values:
            The index values to map to segments.

        """
        import datafusion as dfn

        ctx = self.dataset.catalog.ctx

        df_ranges = self.get_index_ranges()
        datatype = df_ranges.schema().field(f"{index}:start").type
        df_indices = ctx.from_pydict({index: pa.array(values, type=datatype)})
        return df_ranges.join_on(
            df_indices, (dfn.col(index) >= dfn.col(f"{index}:start")) & (dfn.col(index) <= dfn.col(f"{index}:end"))
        ).select(
            "rerun_segment_id",
            index,
        )

    def _dataframe_to_index_values_dict(
        self, df: datafusion.DataFrame, index: str | None
    ) -> dict[str, IndexValuesLike]:
        """
        Convert a DataFrame with segment_id + index columns to a dict.

        Parameters
        ----------
        df:
            A DataFrame with a `rerun_segment_id` column and an `index` column, one row per value.
        index:
            The name of the index column. Must not be `None`.

        """

        import datafusion as dfn

        if "rerun_segment_id" not in df.schema().names:
            raise ValueError("using_index_values DataFrame must have a 'rerun_segment_id' column")

        if index is None:
            raise ValueError("index must be provided when using_index_values is a DataFrame")

        if index not in df.schema().names:
            raise ValueError(f"using_index_values DataFrame must have an '{index}' column")

        table = pa.table(
            df.aggregate(
                ["rerun_segment_id"], [dfn.functions.array_agg(dfn.col(index), order_by=dfn.col(index)).alias(index)]
            )
        )

        # Group by segment_id
        segment_id_col = table.column("rerun_segment_id")
        index_col = table.column(index)

        return {segment_id_col[i].as_py(): index_col[i].values.to_numpy() for i in range(table.num_rows)}


class TableEntry(Entry[TableEntryInternal]):
    """
    A table entry in the catalog.

    Note: this object acts as a table provider for DataFusion.
    """

    def __datafusion_table_provider__(self, session: object) -> object:
        """Returns a DataFusion table provider capsule."""

        return self._internal.__datafusion_table_provider__(session)

    def reader(self) -> datafusion.DataFrame:
        """Registers the table with the DataFusion context and return a DataFrame."""

        return self._internal.reader()

    def to_arrow_reader(self) -> pa.RecordBatchReader:
        """Convert this table to a [`pyarrow.RecordBatchReader`][]."""

        return self._internal.to_arrow_reader()

    @property
    def storage_url(self) -> str:
        """The table's storage URL."""

        return self._internal.storage_url

    @property
    def storage_location(self) -> str | None:
        """
        Alias of the storage location that holds the table.

        `None` if the server reports none, as for a table that predates storage locations for tables.
        """

        return self._internal.storage_location

    def arrow_schema(self) -> pa.Schema:
        """Returns the Arrow schema of the table."""

        return self.reader().schema()

    # TODO(RR-6587): Upload and register a local table blueprint in one call.
    @overload
    def register_blueprint(
        self,
        uri: str,
        name: str | None = None,
        *,
        set_default: bool = True,
        storage_location: str | None = None,
    ) -> RegisteredBlueprint: ...

    # TODO(RR-6315): Remove the deprecated overload and object_store_config keyword.
    @overload
    @deprecated("object_store_config is deprecated; use storage_location instead.", category=None)
    def register_blueprint(
        self,
        uri: str,
        name: str | None = None,
        *,
        set_default: bool = True,
        object_store_config: str | None,
    ) -> RegisteredBlueprint: ...

    def register_blueprint(
        self,
        uri: str,
        name: str | None = None,
        *,
        set_default: bool = True,
        storage_location: str | None = None,
        object_store_config: str | None = None,
    ) -> RegisteredBlueprint:
        """
        Register an existing .rbl visible to the server as a blueprint of this table, and return the registered blueprint.

        By default, also set this blueprint as default.

        With `name`, the blueprint is registered under that name.
        If another blueprint has `name`, this raises `AlreadyExistsError` and leaves the registered blueprints and the default blueprint unchanged.
        Without `name`, a new blueprint has no name, and a warning is logged once per process.
        Registering the same .rbl again replaces it, and renames it to `name` if `name` is given and differs.
        See [`RegisteredBlueprint.name`][rerun.catalog.RegisteredBlueprint.name] for how names work.

        The URI is read by the server; this method does not upload a local file.
        See [Configure table layouts and segment previews](https://rerun.com/docs/visualize/browse-datasets#configure-table-layouts-and-segment-previews)
        for examples of configuring columns, cards, and previews, then saving and registering the result.

        The associated blueprint dataset is owned by this table for lifecycle purposes.
        Deleting this table also deletes the associated blueprint dataset and its storage.

        Parameters
        ----------
        uri:
            The URI of the .rbl file, as read by the server.
        name:
            The name to register the blueprint under, or `None` for no name.
            A `bool` here is taken as `set_default` passed by position, which is deprecated.
        set_default:
            Whether to also set the blueprint as the table's default blueprint.
        storage_location:
            The alias of the storage location that holds `uri`, as configured in the catalog.
            If `None`, the server infers the object store from the URI.
        object_store_config:
            The deprecated name of `storage_location`. Supplying both raises `ValueError`.

        """
        storage_location = _resolve_storage_location(storage_location, object_store_config)

        name, set_default = _name_and_set_default(name, set_default=set_default)

        blueprint = _registered_blueprint_from_internal(
            self._internal,
            self._internal.blueprint_dataset().register_blueprint(uri, name, storage_location, kind="table"),
        )

        if set_default:
            self.set_default_blueprint(blueprint)

        return blueprint

    def blueprints(self) -> list[RegisteredBlueprint]:
        """Lists all blueprints currently registered with this table, oldest registration first."""

        return [
            _registered_blueprint_from_internal(self._internal, blueprint)
            for blueprint in self._internal.blueprint_dataset().blueprints()
        ]

    def get_blueprint_by_name(self, name: str) -> RegisteredBlueprint | None:
        """
        Return the blueprint of this table with this name, or `None` if no blueprint has it.

        Rename the returned blueprint with [`RegisteredBlueprint.rename`][rerun.catalog.RegisteredBlueprint.rename].
        """

        return _optional_registered_blueprint(
            self._internal, self._internal.blueprint_dataset().blueprint_by_name(name)
        )

    def set_default_blueprint(self, blueprint: RegisteredBlueprint | None) -> None:
        """Set an already-registered blueprint as default for this table, or clear the default with `None`."""

        self._internal.set_default_blueprint(None if blueprint is None else blueprint.id)

    def default_blueprint(self) -> RegisteredBlueprint | None:
        """
        Return the default blueprint, or `None` if none is set.

        This doesn't check that the blueprint is registered, and an unregistered one comes back without a name.
        """

        return _optional_registered_blueprint(self._internal, self._internal.default_blueprint())

    def blueprint_dataset(self) -> DatasetEntry:
        """
        The associated blueprint dataset.

        Tables get a blueprint dataset automatically when they are created.
        For tables created by older servers, this creates the missing blueprint dataset before returning.

        The associated blueprint dataset is owned by this table for lifecycle purposes.
        Deleting this table also deletes the associated blueprint dataset and its storage.

        """

        return DatasetEntry(self._internal.blueprint_dataset())

    # ---

    def append(
        self,
        batches: _BatchesType | None = None,
        **named_params: Any,
    ) -> None:
        """
        Append to the Table.

        Parameters
        ----------
        batches
            Arrow data to append to the table. Can be a RecordBatchReader, a single RecordBatch, a list of
            RecordBatches, or a list of lists of RecordBatches (as returned by `datafusion.DataFrame.collect()`).
            If reading from a RecordBatchReader fails, a `ValueError` is raised, and the batches read before the
            failure are already written.
        **named_params
            Each named parameter corresponds to a column in the table.

        """
        self._write(batches, named_params, TableInsertModeInternal.APPEND)

    def overwrite(
        self,
        batches: _BatchesType | None = None,
        **named_params: Any,
    ) -> None:
        """
        Overwrite the Table with new data.

        Parameters
        ----------
        batches
            Arrow data to overwrite the table with. Can be a RecordBatchReader, a single RecordBatch, a list of
            RecordBatches, or a list of lists of RecordBatches (as returned by `datafusion.DataFrame.collect()`).
            If reading from a RecordBatchReader fails, a `ValueError` is raised, and the batches read before the
            failure are already written.

        **named_params
            Each named parameter corresponds to a column in the table.

        """
        self._write(batches, named_params, TableInsertModeInternal.OVERWRITE)

    def upsert(
        self,
        batches: _BatchesType | None = None,
        **named_params: Any,
    ) -> None:
        """
        Upsert data into the Table.

        To use upsert, the table must contain a column with the metadata:
        ```
            {"rerun:is_table_index" = "true"}
        ```

        Any row with a matching index value will have the new data inserted.
        Any row without a matching index value will be appended as a new row.

        Parameters
        ----------
        batches
            Arrow data to upsert into the table. Can be a RecordBatchReader, a single RecordBatch, a list of
            RecordBatches, or a list of lists of RecordBatches (as returned by `datafusion.DataFrame.collect()`).
            If reading from a RecordBatchReader fails, a `ValueError` is raised, and the batches read before the
            failure are already written.
        **named_params
            Each named parameter corresponds to a column in the table

        """
        self._write(batches, named_params, TableInsertModeInternal.REPLACE)

    def _write(
        self,
        batches: _BatchesType | None,
        named_params: dict[str, Any],
        insert_mode: TableInsertModeInternal,
    ) -> None:
        """
        Internal helper that implements append/overwrite/upsert.

        At most one of `batches` and `named_params` may be provided; with neither, nothing is written.

        Parameters
        ----------
        batches:
            The record batches to write, or `None` to write `named_params` instead.
        named_params:
            Column values keyed by column name, or empty to write `batches` instead.
        insert_mode:
            How the rows are inserted.

        """
        if batches is not None and len(named_params) > 0:
            raise TypeError("Cannot pass both batches and named parameters. Use one or the other.")

        if batches is not None:
            self._write_batches(batches, insert_mode=insert_mode)
        else:
            self._write_named_params(named_params, insert_mode=insert_mode)

    def _write_batches(
        self,
        batches: _BatchesType,
        insert_mode: TableInsertModeInternal,
    ) -> None:
        """
        Internal helper to write batches to the table.

        Parameters
        ----------
        batches:
            The record batches to write.
        insert_mode:
            How the rows are inserted.

        """
        # If already a RecordBatchReader, pass it directly
        if isinstance(batches, RecordBatchReader):
            self._internal.write_batches(batches, insert_mode=insert_mode)
            return

        flat_batches = self._flatten_batches(batches)
        if len(flat_batches) == 0:
            return
        schema = flat_batches[0].schema
        reader = RecordBatchReader.from_batches(schema, flat_batches)
        self._internal.write_batches(reader, insert_mode=insert_mode)

    def _flatten_batches(
        self,
        batches: pa.RecordBatch | Sequence[pa.RecordBatch] | Sequence[Sequence[pa.RecordBatch]],
    ) -> list[pa.RecordBatch]:
        """Flatten batches to a list of RecordBatches."""
        if isinstance(batches, pa.RecordBatch):
            return [batches]

        result = []
        for item in batches:
            if isinstance(item, pa.RecordBatch):
                result.append(item)
            elif isinstance(item, Sequence):
                result.extend(item)
            else:
                raise TypeError(f"Unexpected type: {type(item)}")
        return result

    def _write_named_params(
        self,
        named_params: dict[str, Any],
        insert_mode: TableInsertModeInternal,
    ) -> None:
        """
        Internal helper to write named parameters to the table.

        Parameters
        ----------
        named_params:
            Column values keyed by column name.
        insert_mode:
            How the rows are inserted.

        """
        batch = _python_objects_to_record_batch(self.arrow_schema(), named_params)
        if batch is not None:
            reader = RecordBatchReader.from_batches(batch.schema, [batch])
            self._internal.write_batches(reader, insert_mode=insert_mode)


def _python_objects_to_record_batch(schema: pa.Schema, named_params: dict[str, Any]) -> pa.RecordBatch:
    cast_params = {}
    expected_len = None

    for name, value in named_params.items():
        field = schema.field(name)
        if field is None:
            raise ValueError(f"Column {name} does not exist in table")

        if isinstance(value, str):
            value = [value]

        try:
            cast_value = pa.array(value, type=field.type)
        except TypeError:
            cast_value = pa.array([value], type=field.type)

        cast_params[name] = cast_value

        if expected_len is None:
            expected_len = len(cast_value)
        else:
            if len(cast_value) != expected_len:
                error = (
                    f"Columns have mismatched number of rows. "
                    f"Column '{name}' has {len(cast_value)} rows but expected {expected_len}."
                )

                if pa.types.is_list(field.type) or pa.types.is_large_list(field.type):
                    error += f" Hint: For single-row list-typed columns, wrap your list in another list: {name}=[[…]] instead of {name}=[…]"

                raise ValueError(error)

    if expected_len is None or expected_len == 0:
        return

    columns = []
    for field in schema:
        if field.name in cast_params:
            columns.append(cast_params[field.name])
        else:
            columns.append(pa.array([None] * expected_len, type=field.type))

    return pa.RecordBatch.from_arrays(columns, schema=schema)
