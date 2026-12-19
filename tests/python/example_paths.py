"""Locate the shared catalogue next to this repository or in a CI checkout."""

import os
from pathlib import Path

PYTHON_EXAMPLES = (
    Path(
        os.environ.get(
            "ROOMKIT_EXAMPLES_DIR", Path(__file__).resolve().parents[3] / "roomkit-examples"
        )
    )
    / "python"
)
