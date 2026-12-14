from __future__ import annotations

from os import PathLike, fspath
from pathlib import Path
from typing import TYPE_CHECKING, Literal, overload

from typing_extensions import Self

from rerun_bindings import _ServerInternal

from .catalog import CatalogClient

if TYPE_CHECKING:
    from collections.abc import Sequence
    from types import TracebackType

__all__ = ["Server"]


class Server:
    """
    A Rerun server instance.

    This class allows you to start and manage a Rerun server programmatically.
    The server hosts recordings and serves them via HTTP, and provides access to
    the catalog through a client connection.
    When the object goes out of scope the server is automatically shut down.

    The server can be used as a context manager, which will automatically shut down
    the server when exiting the context.

    Example
    -------
    ```python
    import rerun as rr

    # Start a server with some datasets
    with rr.server.Server(port=9876, datasets={"my_data": ["path/to/data.rrd"]}) as server:
        client = server.client()

        # Use the client to interact with the catalog
        dataset = client.get_dataset("my_data")
    ```

    """

    @overload
    def __init__(
        self,
        *,
        host: str = ...,
        port: int | None = ...,
        datasets: dict[str, str | PathLike[str] | Sequence[str | PathLike[str]]] | None = ...,
        tables: dict[str, PathLike[str]] | None = ...,
        storage: dict[str, str | PathLike[str]] | None = ...,
        read_only_storage: dict[str, str | PathLike[str]] | None = ...,
        temporary: Literal[False] = ...,
    ) -> None: ...

    @overload
    def __init__(
        self,
        *,
        host: str = ...,
        port: int | None = ...,
        datasets: dict[str, str | PathLike[str] | Sequence[str | PathLike[str]]] | None = ...,
        tables: dict[str, PathLike[str]] | None = ...,
        storage: None = ...,
        read_only_storage: None = ...,
        temporary: bool,
    ) -> None: ...

    def __init__(
        self,
        *,
        host: str = "127.0.0.1",
        port: int | None = None,
        datasets: dict[str, str | PathLike[str] | Sequence[str | PathLike[str]]] | None = None,
        tables: dict[str, PathLike[str]] | None = None,
        storage: dict[str, str | PathLike[str]] | None = None,
        read_only_storage: dict[str, str | PathLike[str]] | None = None,
        temporary: bool = False,
    ) -> None:
        """
        Create a new Rerun server instance and start it.

        The server will host recordings and serve them via HTTP. If datasets are provided, they will be loaded and made
        available when the server starts.

        Parameters
        ----------
        host:
            The IP address to bind the server to.
            The default, `"127.0.0.1"`, only accepts connections from this machine.
            Use `"0.0.0.0"` to also accept connections from other machines.
        port:
            The port to bind the server to, or `None` (or `0`) to let the OS select a random
            available port. Use `url()` to get the address of the running server.
        datasets:
            Optional dictionary specifying dataset to load in the server at startup. Values in the dictionary may be
            either of:
            - a single path: must be a directory, all the RRDs it contains will be registered
            - a sequence of paths: each path must be a RRD file, which will all be registered
        tables:
            Optional dictionary mapping table names to lance file paths which will be loaded and made available when the
            server starts.
        storage:
            Local directories by alias. Relative paths use the server's working directory at startup.
            Storage directories must be distinct and cannot contain one another.
            Set `default` to override the `default_storage` subdirectory of the viewer's data directory.
        read_only_storage:
            Existing local directories by alias that the server never writes to; registration still reads from them.
            If `default` is read-only, writes must target a writable alias.
        temporary:
            Use a private temporary directory removed on shutdown. Do not specify any storage locations.

        """

        # Port 0 lets the OS pick a free port for us. `url()` reports the actual port.
        resolved_port = 0 if port is None else port

        all_datasets = {}
        all_dataset_prefixes = {}

        if datasets is not None:
            for name, path in datasets.items():
                if isinstance(path, str | PathLike):
                    path = Path(path)

                    if not path.is_dir():
                        raise ValueError(f"Prefix path '{path}' for dataset '{name}' must be a directory.")

                    all_dataset_prefixes[name] = str(path.absolute())
                else:
                    paths = [Path(p) for p in path]
                    for p in paths:
                        if not p.is_file():
                            raise ValueError(f"Path '{p}' for dataset '{name}' must be a RRD file.")

                    all_datasets[name] = [str(p.absolute()) for p in paths]

        self._internal = _ServerInternal(
            host=host,
            port=resolved_port,
            datasets=all_datasets,
            dataset_prefixes=all_dataset_prefixes,
            storage={alias: fspath(path) for alias, path in (storage or {}).items()},
            read_only_storage={alias: fspath(path) for alias, path in (read_only_storage or {}).items()},
            temporary=temporary,
            tables={name: str(path) for name, path in (tables or {}).items()},
        )

    def url(self) -> str:
        """Get the URL of the server to which clients can connect."""
        return self._internal.url()

    def host(self) -> str:
        """Get the host (IP) that we've bound the server to."""
        return self._internal.host()

    def client(self) -> CatalogClient:
        """
        Get a CatalogClient connected to this server.

        The client can be used to interact with the server's catalog, including
        querying datasets and tables.

        Note: the `datafusion` package is required to use the client. The client
        initialization will fail with an error if the package is not installed.

        Returns
        -------
        CatalogClient
            A client for interacting with the server's catalog.

        Raises
        ------
        RuntimeError
            If the server is not running.

        """
        if not self._internal.is_running():
            raise RuntimeError("Cannot create client: server is not running.")

        return CatalogClient(self._internal.url(), token=None)

    def is_running(self) -> bool:
        """
        Check if the server is currently running.

        Returns
        -------
        bool
            `True` if the server is running, `False` otherwise.

        """
        return self._internal.is_running()

    def shutdown(self) -> None:
        """
        Stop the server.

        After calling this method, the server will no longer be accessible.

        Raises
        ------
        RuntimeError
            If the server is not running.

        """
        self._internal.shutdown()

    def _inject_error(self, method: str) -> None:
        """Testing utility: make the given gRPC method fail with a ``NotFound`` error."""
        self._internal.inject_error(method)

    def _clear_injected_error(self, method: str) -> None:
        """Testing utility: stop failing a previously injected endpoint."""
        self._internal.clear_injected_error(method)

    def __enter__(self) -> Self:
        """Enter the context manager, returning the server instance."""
        return self

    def __exit__(
        self, exc_type: type[BaseException] | None, exc_value: BaseException | None, traceback: TracebackType | None
    ) -> None:
        """
        Exit the context manager, shutting down the server.

        Parameters
        ----------
        exc_type:
            The type of the exception that ended the `with` block, if any.
        exc_value:
            The exception that ended the `with` block, if any.
        traceback:
            The traceback of that exception, if any.

        """
        self._internal.shutdown()
