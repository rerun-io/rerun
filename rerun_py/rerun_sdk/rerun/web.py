from __future__ import annotations

from pathlib import Path

import rerun_bindings as bindings


def _packaged_assets_archive_path() -> str | None:
    """
    Path to the web viewer assets archive shipped in the wheel, or `None` if absent.

    Some wheels are built without web viewer assets embedded in the extension module.
    They instead ship the assets as `rerun/web_viewer.zip`,
    which is expected to be served from disk.
    """
    path = Path(__file__).parent / "web_viewer.zip"
    return str(path) if path.is_file() else None


def serve_web_viewer(
    *,
    bind_ip: str = "127.0.0.1",
    web_port: int | None = None,
    open_browser: bool = True,
    connect_to: str | None = None,
) -> str:
    """
    Host a web viewer over HTTP.

    You can pass this function the URL returned from [`rerun.serve_relay`][] and  [`rerun.RecordingStream.serve_relay`][]
    so that the spawned web viewer connects to that server.

    Note that this is NOT a log sink, and this does NOT host a Rerun Relay.
    If you want to log data to a Rerun Relay and connect the web viewer to it, you can do so like this:
    ```
    server_uri = rr.serve_relay()
    rr.serve_web_viewer(connect_to=server_uri)
    ```

    This function returns immediately.
    In order to keep the web server running you must keep the Python process running too.

    Parameters
    ----------
    bind_ip:
        The IP address to listen on.
        The default, `"127.0.0.1"`, only accepts connections from this machine.
        Use `"0.0.0.0"` to also accept connections from other machines, or through published container ports.
    web_port:
        The port to serve the web viewer on.
        Defaults to 9090, or to a free port if 9090 is already in use.
        Pass `0` to always use a free port; the returned URL has the port.
    open_browser:
        Open the default browser to the viewer.
    connect_to:
        The URL the web viewer will connect to.

    Returns
    -------
    str
        The URL of the web viewer.
        A browser that opens it gets a viewer that connects to `connect_to`.

    Raises
    ------
    RuntimeError
        If you set `web_port` and that port is already in use.

    """

    return bindings.serve_web_viewer(
        bind_ip=bind_ip,
        web_port=web_port,
        open_browser=open_browser,
        connect_to=connect_to,
        assets_archive_path=_packaged_assets_archive_path(),
    )
