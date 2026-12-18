"""Run Lychee with file URL remaps for the published docs redirects."""

from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from .check_doc_redirects import DOCS_ROOT, load_redirects

# Absolute links to the docs site, which map onto `docs/content` so their `#fragments` are checked offline.
# Lychee applies only the first remap that matches, so the redirect rules come before the generic rule.
DOCS_URL = r"https://(?:www\.)?rerun\.(?:io|com)/docs/"

# Absolute docs URLs in released history (`CHANGELOG.md`, `changelog/changeset-*.md`) that we don't edit
# although their page or section has moved since. They are remapped to themselves, so they stay unchecked offline.
RELEASED_HISTORY_URLS = [
    "https://rerun.io/docs/agents#agent-panel",
]


def remap(source: str, destination: str) -> str:
    old = (DOCS_ROOT / f"{source}.md").as_uri()
    page, separator, fragment = destination.partition("#")
    if not page.startswith(("http://", "https://")):
        target = DOCS_ROOT / f"{page}.md"
        if not target.is_file() and (DOCS_ROOT / page).is_dir():
            target = DOCS_ROOT / page / "index.md"
        page = target.as_uri()

    # Keep the incoming fragment unless the redirect specifies one.
    replacement = (page + separator + fragment).replace("$", "$$")
    return rf"^(?:{re.escape(old)}|{DOCS_URL}{re.escape(source)}/?)(#.*)?$ {replacement}{'' if separator else '$1'}"


def docs_url_remap() -> str:
    """
    Map `https://rerun.com/docs/<page>` onto `docs/content/<page>.md`.

    Only the current top-level sections match: other first segments are versions (`/docs/0.24/…`) or not docs pages.
    `changelog` is left out: the newest changeset pages only go live after their release (see `lychee.toml`).
    """
    sections = sorted({p.stem for p in DOCS_ROOT.iterdir() if p.suffix == ".md" or p.is_dir()} - {"changelog"})
    pattern = rf"^{DOCS_URL}((?:{'|'.join(map(re.escape, sections))})(?:/[^#?]*?)?)/?(#.*)?$"
    return f"{pattern} {DOCS_ROOT.as_uri()}/$1.md$2"


def main() -> int:
    rules = [f"^{re.escape(url)}$ {url}" for url in RELEASED_HISTORY_URLS]
    rules += [remap(source, dest) for source, dest in load_redirects().items()]
    rules.append(docs_url_remap())
    with TemporaryDirectory() as temp:
        config = Path(temp) / "lychee.toml"
        config.write_text(f"remap = {json.dumps(rules)}\n" + Path("lychee.toml").read_text())
        return subprocess.run(["lychee", "--config", str(config), *sys.argv[1:]], check=False).returncode


if __name__ == "__main__":
    sys.exit(main())
