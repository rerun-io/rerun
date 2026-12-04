from __future__ import annotations

from pathlib import Path
from unittest.mock import Mock

import pytest
from rerun.catalog import WriteOperation, WriteStatus


def test_failed_metadata_update_reports_registration_and_is_not_retried() -> None:
    storage_url = Path("/uploads/dashboard.rbl").as_uri()
    internal = Mock()
    internal.wait.return_value = (["dashboard"], storage_url, None)
    configure = Mock(side_effect=ValueError("blueprint name is taken"))
    operation = WriteOperation(internal, configure)

    for _ in range(2):
        with pytest.raises(ValueError, match="blueprint name is taken") as error:
            operation.wait()
        assert error.value.__notes__ == [
            f"Registration succeeded but configuration failed.\nSegments: ['dashboard']\nStorage URL: {storage_url}"
        ]
        assert operation.status() == WriteStatus.FAILED
    configure.assert_called_once_with(["dashboard"])
