"""
`_wait_for_processes` against real processes and the real psutil.

The `Viewer.quit()` tests in `test_viewer_client.py` mock psutil, and that module needs the `catalog` extra, so
only this test runs the psutil calls in `py-test-wheel-extra --extra numpy1`, which pins an old psutil.
"""

from __future__ import annotations

import subprocess
import sys

from rerun import _viewer


def test_wait_for_processes_with_a_real_process() -> None:
    child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"])
    try:
        process = _viewer.psutil.Process(child.pid)
        assert process in _viewer.psutil.Process().children(recursive=True)
        assert _viewer._wait_for_processes([process], timeout=0.1) == [process]

        child.kill()
        assert _viewer._wait_for_processes([process], timeout=10.0) == []
    finally:
        child.kill()
        child.wait()
