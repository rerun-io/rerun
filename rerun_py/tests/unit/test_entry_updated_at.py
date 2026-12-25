"""Tests for `Entry.updated_at()` refreshing cached entry details."""

from __future__ import annotations

import inspect

import pyarrow as pa
from rerun.catalog import CatalogClient, DatasetEntry, Entry, TableEntry
from rerun.server import Server


def test_updated_at_is_a_method() -> None:
    assert inspect.isfunction(Entry.updated_at)
    assert not isinstance(inspect.getattr_static(Entry, "updated_at"), property)
    assert isinstance(inspect.getattr_static(Entry, "created_at"), property)


def test_dataset_updated_at_refreshes_stale_entry_details() -> None:
    with Server(temporary=True, host="127.0.0.1") as server:
        client = server.client()
        dataset = client.create_dataset("updated_at_dataset")
        _assert_updated_at_refreshes_after_rename(client, dataset, "updated_at_dataset_renamed")


def test_table_updated_at_refreshes_stale_entry_details() -> None:
    with Server(temporary=True, host="127.0.0.1") as server:
        client = server.client()
        table = client.create_table("updated_at_table", pa.schema([pa.field("id", pa.int32())]))
        _assert_updated_at_refreshes_after_rename(client, table, "updated_at_table_renamed")


def _assert_updated_at_refreshes_after_rename(
    client: CatalogClient,
    entry: DatasetEntry | TableEntry,
    new_name: str,
) -> None:
    cached_before = entry._internal.entry_details().updated_at
    original_name = entry.name

    other: DatasetEntry | TableEntry
    if isinstance(entry, DatasetEntry):
        other = client.get_dataset(name=original_name)
    else:
        other = client.get_table(name=original_name)
    other.set_name(new_name)

    # The original handle still holds the snapshot from when it was fetched.
    assert entry._internal.entry_details().updated_at == cached_before
    assert entry.name == original_name

    refreshed = entry.updated_at()

    assert refreshed > cached_before
    assert entry._internal.entry_details().updated_at == refreshed
    assert entry.name == new_name
