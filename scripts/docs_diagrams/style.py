"""
The diagram style: colors, type, sizes and the font metrics used to fit labels.

The values mirror the product visuals of the website, defined in
`src/lib/ds/styles/visuals.css` of the `landing` repository. When those
tokens change, change them here too, so the docs and the website keep one look.

A diagram has a transparent background and no frame, so it sits in the page
like its text; the page sets the space around it. It is drawn for the dark
docs page, and the site inverts it on light pages (`img.diagram` in the
website's `prose.css`).
"""

from __future__ import annotations

import base64
from functools import cache
from pathlib import Path

FONT_DIR = Path(__file__).parent / "fonts"

# -- color -----------------------------------------------------------------


def white(alpha: float) -> str:
    return f"rgba(255,255,255,{alpha})"


PAGE = "#000"  # --color-surface: the dark docs page, behind the transparent SVG
RAISED = white(0.04)  # --visual-surface-raised: the fill of a box
BORDER = white(0.08)  # --visual-border: outlines and dividers
MARK_MUTED = white(0.15)  # --visual-mark-muted: data at rest
MARK = white(0.34)  # --visual-mark: data, and the lines between boxes
MARK_STRONG = white(0.92)  # --visual-mark-strong: lit data, cursors
NODE_STROKE = MARK_MUTED  # the outline of a node, a step brighter than a frame so it holds its own next to arrows
TEXT_MUTED = "#9b9b9b"  # --visual-text-muted, resolved on the page
TEXT = "#ececec"  # --visual-text, resolved on the page

# --color-accent-*, as given for marks, and lifted toward white for text and
# thin strokes (--visual-accent-text). A diagram draws one or two things in
# an accent, the things it is there to point at, and nothing else.
ACCENTS = {
    "green": ("#86d9a6", "#aae4c1"),  # --color-brand-green
    "blue": ("#186add", "#5d97e7"),  # --color-brand-blue
    "yellow": ("#f6da75", "#f9e59e"),  # --color-brand-yellow
    "red": ("#d72f21", "#e36d64"),  # --color-brand-red
    "sky": ("#9bbfd3", "#b9d2e0"),  # --color-brand-sky
    "purple": ("#c4a4fe", "#d6bfff"),  # --color-token-keyword
}

# The parts of a chunk have one color each, in every diagram that draws them as
# marks, so a reader learns them once. This is the one exception to the rule of
# one or two accents.
ROW_ID = "sky"
INDEX = "purple"  # index columns, timelines and times
COMPONENT = "green"  # component data

# -- type ------------------------------------------------------------------

SANS = "Geist, ui-sans-serif, system-ui, sans-serif"
MONO = '"Geist Mono", ui-monospace, Menlo, monospace'
FS = 13  # --visual-label-size
CODE_FS = 12.5  # --visual-code-size
LH = 16  # line height of a label
MONO_ADVANCE = 0.6  # Geist Mono advance, in em

# -- size ------------------------------------------------------------------

MARGIN = 2  # around the content, so strokes and arrowheads on its edge are not clipped
BOX_RADIUS = 8  # a box: node, group, pill
TIGHT_RADIUS = 4  # --visual-box-radius-tight: a box drawn tight around marks
MARK_RADIUS = 1.5  # --visual-mark-radius
BAR = 6  # --visual-bar-height
MARK_GAP = 3  # --visual-gap-mark
MAX_W = 748  # the docs prose column


@cache
def font_face_css() -> str:
    """`@font-face` rules that embed the fonts, so an SVG shown in an `<img>` uses them too."""
    rules = []
    for family, file in (("Geist", "Geist-var.woff2"), ("Geist Mono", "GeistMono-var.woff2")):
        data = base64.b64encode((FONT_DIR / file).read_bytes()).decode("ascii")
        rules.append(f'@font-face{{font-family:"{family}";src:url(data:font/woff2;base64,{data}) format("woff2")}}')
    return "".join(rules)


def text_width(text: str, *, code: bool) -> float:
    """
    Width of `text` in px, at the label size (or the code size for code).

    Parameters
    ----------
    text:
        The text to measure.
    code:
        Measure with the monospace code size instead of the label font.
    """
    if code:
        return len(text) * CODE_FS * MONO_ADVANCE
    return sum(GEIST_ADVANCE.get(c, 600) for c in text) * FS / 1000


# Advance widths of Geist at weight 400, in units of 1/1000 em.
# Measured from `fonts/Geist-var.woff2` with fontTools.
GEIST_ADVANCE = {
    " ": 250,
    "!": 213,
    '"': 346,
    "#": 478,
    "$": 629,
    "%": 802,
    "&": 620,
    "'": 178,
    "(": 274,
    ")": 274,
    "*": 430,
    "+": 558,
    ",": 201,
    "-": 419,
    ".": 201,
    "/": 480,
    "0": 663,
    "1": 384,
    "2": 619,
    "3": 613,
    "4": 615,
    "5": 626,
    "6": 593,
    "7": 524,
    "8": 604,
    "9": 593,
    ":": 297,
    ";": 297,
    "<": 544,
    "=": 540,
    ">": 544,
    "?": 559,
    "@": 906,
    "A": 668,
    "B": 680,
    "C": 703,
    "D": 694,
    "E": 603,
    "F": 590,
    "G": 700,
    "H": 713,
    "I": 270,
    "J": 597,
    "K": 640,
    "L": 580,
    "M": 877,
    "N": 743,
    "O": 739,
    "P": 650,
    "Q": 733,
    "R": 672,
    "S": 640,
    "T": 552,
    "U": 689,
    "V": 667,
    "W": 945,
    "X": 606,
    "Y": 576,
    "Z": 544,
    "[": 347,
    "\\": 455,
    "]": 347,
    "^": 426,
    "_": 557,
    "`": 248,
    "a": 551,
    "b": 595,
    "c": 546,
    "d": 595,
    "e": 561,
    "f": 395,
    "g": 594,
    "h": 581,
    "i": 244,
    "j": 260,
    "k": 590,
    "l": 267,
    "m": 877,
    "n": 581,
    "o": 573,
    "p": 595,
    "q": 595,
    "r": 379,
    "s": 520,
    "t": 392,
    "u": 575,
    "v": 536,
    "w": 819,
    "x": 585,
    "y": 537,
    "z": 537,
    "{": 389,
    "|": 264,
    "}": 389,
    "~": 523,
    "…": 571,
    "→": 800,
    "←": 800,
    "·": 201,
    "–": 591,
    "—": 907,
    "“": 368,
    "”": 368,
    "‘": 203,
    "’": 203,
    "×": 502,
}
