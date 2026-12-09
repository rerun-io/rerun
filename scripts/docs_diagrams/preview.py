"""
Rasterize diagrams to PNG without a browser, to look at them while editing.

Needs `resvg-py`, `fonttools` and `brotli`, which are not dependencies of the
repository. Run through `uv`, which fetches them on the fly:

    uv run --no-project --with resvg-py --with fonttools --with brotli \
        python scripts/docs_diagrams --png --out /tmp/docs_diagrams
"""

from __future__ import annotations

import tempfile
from pathlib import Path

import style as s


def ttf_fonts(into: Path) -> None:
    """resvg reads TTF but not WOFF2, and ignores the fonts embedded in the SVG, so convert the embedded ones."""
    from fontTools.ttLib import TTFont
    from fontTools.varLib import instancer

    for file in ("Geist-var.woff2", "GeistMono-var.woff2"):
        font = instancer.instantiateVariableFont(TTFont(s.FONT_DIR / file), {"wght": 400})
        font.flavor = None
        font.save(into / file.replace("-var.woff2", "-400.ttf"))


def write_pngs(svgs: list[Path]) -> list[Path]:
    """Render each SVG to a PNG next to it, at twice its size."""
    import resvg_py

    pngs = []
    with tempfile.TemporaryDirectory() as fonts:
        ttf_fonts(Path(fonts))
        for svg in svgs:
            data = resvg_py.svg_to_bytes(svg_path=str(svg), zoom=2, font_dirs=[fonts], skip_system_fonts=True)
            png = svg.with_suffix(".png")
            png.write_bytes(bytes(data))
            pngs.append(png)
    return pngs
