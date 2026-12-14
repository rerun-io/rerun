"""
The drawing primitives every diagram is built from: nodes, groups, arrows and labels.

Coordinates are CSS pixels from the top left of the content, on an 8 px grid.
The docs show a diagram at its intrinsic size, so the same number means the
same size in every diagram.
"""

from __future__ import annotations

import re
from xml.sax.saxutils import escape

import style as s

SLANT = 12  # parallelogram slant
FOLD = 9  # page corner fold
HEAD = 7  # arrowhead length
HEAD_W = 3.5  # arrowhead half width
CORNER = 6  # arrow corner radius
LIST_GAP = 4  # extra space between a heading line and the muted list under it
NW, NH = 152, 40  # default node size
ICON, ICON_GLYPH = 40, 20  # an icon tile, and the icon on it

Segment = tuple[str, bool]  # (text, is_code)

# `{green:text}` in a label draws `text` in the mark color of that accent, to tie it to the marks it becomes.
HIGHLIGHT_RE = re.compile(r"\{([a-z]+):([^{}]*)\}")

# The CSS class suffix of each gray tone.
GRAYS = {"muted": "0", "mark": "1", "strong": "2"}


def parse_label(label: str) -> list[tuple[list[Segment], bool]]:
    """
    Split a label into lines of (segments, muted).

    A newline breaks a line, a line starting with `~` is muted, and text in
    backticks is code. `{tone:text}` highlights `text` (see `HIGHLIGHT_RE`).
    """
    lines = []
    for raw in label.split("\n"):
        muted = raw.startswith("~")
        if muted:
            raw = raw[1:]
        segs: list[Segment] = [(part, bool(i % 2)) for i, part in enumerate(raw.split("`")) if part]
        lines.append((segs, muted))
    return lines


def line_width(segs: list[Segment]) -> float:
    return sum(s.text_width(HIGHLIGHT_RE.sub(r"\2", t), code=code) for t, code in segs)


def line_offsets(lines: list[tuple[list[Segment], bool]]) -> tuple[list[float], float]:
    """Top offset of each line plus the total height."""
    offsets, y = [], 0.0
    for i, (_, muted) in enumerate(lines):
        if i > 0 and muted and not lines[i - 1][1]:
            y += LIST_GAP
        offsets.append(y)
        y += s.LH
    return offsets, y


def label_size(label: str) -> tuple[float, float]:
    lines = parse_label(label)
    return max(line_width(segs) for segs, _ in lines), line_offsets(lines)[1]


def n(v: float) -> str:
    return f"{v:.2f}".rstrip("0").rstrip(".")


class Diagram:
    def __init__(self, name: str, title: str) -> None:
        self.name = name
        self.title = title
        self.back: list[str] = []  # group frames
        self.mid: list[str] = []  # arrows and their labels
        self.front: list[str] = []  # nodes and their labels
        self.top: list[str] = []  # marks and free labels, above everything
        self.w = 0.0
        self.h = 0.0
        self.warnings: list[str] = []
        self.used: set[str] = set()  # optional CSS rules this diagram needs
        # A narrower layout of the same diagram, shown instead on phones.
        self.compact: Diagram | None = None

    def _extend(self, x: float, y: float) -> None:
        self.w = max(self.w, x)
        self.h = max(self.h, y)

    def _warn(self, msg: str) -> None:
        self.warnings.append(f"{self.name}: {msg}")

    # -- text -------------------------------------------------------------

    def text(self, cx: float, cy: float, label: str, cls: str = "", anchor: str = "middle") -> str:
        """
        A label centered on `cy`; centered on `cx`, or starting (`start`) or ending (`end`) at it.

        Parameters
        ----------
        cx:
            X of the anchor point.
        cy:
            Y of the vertical center.
        label:
            The label, in the label markup of `parse_label`.
        cls:
            Extra CSS classes.
        anchor:
            `middle`, `start` or `end`: how the text is aligned to `cx`.
        """
        lines = parse_label(label)
        offsets, total = line_offsets(lines)
        top = cy - total / 2 + s.LH / 2 + s.FS * 0.36
        out = []
        for (segs, muted), offset in zip(lines, offsets, strict=True):
            align = {"start": "l", "end": "r"}.get(anchor, "")
            if anchor == "end":
                self.used.add("end")
            classes = " ".join(c for c in (cls, "m" if muted else "", align) if c)
            attr = f' class="{classes}"' if classes else ""
            body = self._highlight(
                "".join(f'<tspan class="c">{escape(t)}</tspan>' if code else escape(t) for t, code in segs)
            )
            if any(code for _, code in segs):
                self.used.add("code")
            out.append(f'<text x="{n(cx)}" y="{n(top + offset)}"{attr}>{body}</text>')
        unknown = {
            c for segs, _ in lines for t, code in segs if not code for c in HIGHLIGHT_RE.sub(r"\2", t)
        } - s.GEIST_ADVANCE.keys()
        if unknown:
            self._warn(f"label {label!r} has characters without a known width: {''.join(sorted(unknown))}")
        w, h = label_size(label)
        left = {"start": cx, "end": cx - w}.get(anchor, cx - w / 2)
        self._extend(left + w, cy + h / 2)
        if left < 0:
            self._warn(f"label {label!r} starts left of the canvas")
        return "".join(out)

    def _highlight(self, body: str) -> str:
        def tspan(m: re.Match[str]) -> str:
            tone = m.group(1)
            if tone not in s.ACCENTS:
                raise ValueError(f"unknown highlight tone {tone!r}")
            self.used.add(f"highlight-{tone}")
            return f'<tspan class="x-{tone}">{m.group(2)}</tspan>'

        return HIGHLIGHT_RE.sub(tspan, body)

    # -- shapes -----------------------------------------------------------

    def _shape(self, shape: str, x: float, y: float, w: float, h: float, cls: str, ry: float) -> str:
        if shape == "rect":
            return f'<rect class="{cls}" x="{n(x)}" y="{n(y)}" width="{n(w)}" height="{n(h)}" rx="{s.BOX_RADIUS}"/>'
        if shape == "para":
            return f'<path class="{cls}" d="M{n(x + SLANT)} {n(y)}H{n(x + w)}L{n(x + w - SLANT)} {n(y + h)}H{n(x)}Z"/>'
        if shape == "hex":
            tip = min(h / 2, SLANT)
            return (
                f'<path class="{cls}" d="M{n(x + tip)} {n(y)}H{n(x + w - tip)}L{n(x + w)} {n(y + h / 2)}'
                f'L{n(x + w - tip)} {n(y + h)}H{n(x + tip)}L{n(x)} {n(y + h / 2)}Z"/>'
            )
        if shape == "page":
            return (
                f'<path class="{cls}" d="M{n(x)} {n(y)}H{n(x + w - FOLD)}L{n(x + w)} {n(y + FOLD)}'
                f'V{n(y + h)}H{n(x)}Z"/>'
                f'<path class="{cls} o" d="M{n(x + w - FOLD)} {n(y)}V{n(y + FOLD)}H{n(x + w)}"/>'
            )
        if shape == "cyl":
            rx = w / 2
            return (
                f'<path class="{cls}" d="M{n(x)} {n(y + ry)}A{n(rx)} {n(ry)} 0 0 1 {n(x + w)} {n(y + ry)}'
                f'V{n(y + h - ry)}A{n(rx)} {n(ry)} 0 0 1 {n(x)} {n(y + h - ry)}Z"/>'
                f'<path class="{cls} o" d="M{n(x)} {n(y + ry)}A{n(rx)} {n(ry)} 0 0 0 {n(x + w)} {n(y + ry)}"/>'
            )
        raise ValueError(shape)

    def node(
        self,
        x: float,
        y: float,
        w: float,
        h: float,
        label: str,
        shape: str = "rect",
        *,
        dashed: bool = False,
        accent: str | None = None,
    ) -> None:
        """
        A box with a centered label.

        `shape` says what the node is: `rect` for a component or a step, `cyl`
        for a store, `page` for a file, `para` for an input or an output, `hex`
        for an entity path.
        `accent` (a key of `style.ACCENTS`) draws it in color, for the one or two
        things the diagram is about.

        Parameters
        ----------
        x:
            Left edge.
        y:
            Top edge.
        w:
            Width.
        h:
            Height.
        label:
            The label, centered in the node.
        shape:
            One of `rect`, `cyl`, `page`, `para` or `hex`.
        dashed:
            Mark the node as optional.
        accent:
            Key of `style.ACCENTS` to draw the node in, or `None` for gray.
        """
        ry = 6
        cls = "n"
        if dashed:
            cls += " d"
            self.used.add("dashed")
        if accent:
            cls += f" a-{accent}"
            self.used.add(f"accent-{accent}")
        self.front.append(self._shape(shape, x, y, w, h, cls, ry))
        cy = y + h / 2 + (ry if shape == "cyl" else 0)
        self.front.append(self.text(x + w / 2, cy, label, f"t-{accent}" if accent else ""))
        self._extend(x + w, y + h)
        lw, lh = label_size(label)
        room = w - 16 - (2 * SLANT if shape in ("para", "hex") else 0)
        if lw > room:
            self._warn(f"label {label!r} is {lw:.0f} wide, node has room for {room:.0f}")
        if lh > h - 8:
            self._warn(f"label {label!r} is {lh:.0f} tall, node is {h:.0f}")

    def group(
        self,
        x: float,
        y: float,
        w: float,
        h: float,
        label: str,
        shape: str = "rect",
        label_dy: float = 18,
        *,
        dotted: bool = False,
        accent: str | None = None,
    ) -> None:
        """
        An unfilled frame around other nodes.

        Rect groups are labelled top-left, cylinder groups top-center under the rim.
        A dotted group is brighter, for a level between a process and its nodes.

        Parameters
        ----------
        x:
            Left edge.
        y:
            Top edge.
        w:
            Width.
        h:
            Height.
        label:
            The label of the frame.
        shape:
            `rect` or `cyl`.
        label_dy:
            Distance of the label from the top of a rect group.
        dotted:
            Draw a brighter, dotted frame.
        accent:
            Key of `style.ACCENTS` to draw the frame in, or `None` for gray.
        """
        ry = 10
        cls = "g"
        tcls = "m"
        if dotted:
            cls += " gp"
            self.used.add("dotted-group")
        if accent:
            cls += f" a-{accent}"
            tcls = f"t-{accent}"
            self.used.add(f"accent-{accent}")
        self.back.append(self._shape(shape, x, y, w, h, cls, ry))
        if shape == "cyl":
            self.back.append(self.text(x + w / 2, y + 2 * ry + 18, label, tcls))
        else:
            self.back.append(self.text(x + 12, y + label_dy, label, tcls, anchor="start"))
        self._extend(x + w, y + h)

    def process(self, x: float, y: float, w: float, h: float, label: str) -> None:
        """
        A process: an unfilled frame, brighter than a group, labelled top-left in full text color.

        Parameters
        ----------
        x:
            Left edge.
        y:
            Top edge.
        w:
            Width.
        h:
            Height.
        label:
            The label of the frame.
        """
        self.used.add("process")
        self.back.append(self._shape("rect", x, y, w, h, "pr", 0))
        self.back.append(self.text(x + 12, y + 18, label, anchor="start"))
        self._extend(x + w, y + h)

    def panes(self, x: float, y: float, w: float, h: float) -> None:
        """
        A schematic Viewer viewport: one wide view above two smaller ones.

        Parameters
        ----------
        x:
            Left edge.
        y:
            Top edge.
        w:
            Width.
        h:
            Height.
        """
        split_y = y + round(h * 0.55)
        split_x = x + round(w * 0.5)
        self.front.append(
            f'<rect class="n" x="{n(x)}" y="{n(y)}" width="{n(w)}" height="{n(h)}" rx="{s.TIGHT_RADIUS}"/>'
            f'<path class="o" d="M{n(x)} {n(split_y)}H{n(x + w)}M{n(split_x)} {n(split_y)}V{n(y + h)}"/>'
        )
        self._extend(x + w, y + h)

    # -- arrows -----------------------------------------------------------

    def arrow(
        self,
        pts: list[tuple[float, float]],
        label: str | None = None,
        seg: int = 0,
        t: float = 0.5,
        *,
        dashed: bool = False,
        head: bool = True,
        tone: str | None = None,
    ) -> None:
        """
        An orthogonal polyline through `pts`, with an arrowhead at the end unless `head` is false.

        `label` sits in a gap on segment `seg`, at fraction `t` along it.
        `tone` (a key of `style.ACCENTS`) colors the arrow like the marks it points at.

        Parameters
        ----------
        pts:
            Corner points of the polyline. Each segment must be horizontal or vertical.
        label:
            Text to put in a gap in the line, or `None`.
        seg:
            Index of the segment that holds the label.
        t:
            Fraction along segment `seg` at which the label is centered.
        dashed:
            Mark the path as optional.
        head:
            Whether to draw an arrowhead at the last point.
        tone:
            `muted`, `mark`, `strong` or a key of `style.ACCENTS`, or `None` for the default.
        """
        if dashed:
            self.used.add("dashed")
        line_cls = f" {self._tone(tone, 'r')}" if tone else ""
        head_cls = f" {self._tone(tone, 'k')}" if tone else ""
        last = len(pts) - 2
        d: list[str] = []
        for i in range(len(pts) - 1):
            (ax, ay), (bx, by) = pts[i], pts[i + 1]
            length = abs(bx - ax) + abs(by - ay)
            if ax != bx and ay != by:
                self._warn(f"arrow segment {pts[i]} to {pts[i + 1]} is not orthogonal")
            ux, uy = (bx - ax) / length, (by - ay) / length
            r_in = min(CORNER, length / 2) if i > 0 else 0
            r_out = min(CORNER, length / 2) if i < last else (HEAD if head else 0)
            sx, sy = ax + ux * r_in, ay + uy * r_in
            ex, ey = bx - ux * r_out, by - uy * r_out
            if i == 0:
                d.append(f"M{n(sx)} {n(sy)}")
            if label is not None and i == seg:
                lw, lh = label_size(label)
                half = lw / 2 + 6 if uy == 0 else lh / 2 + 3
                cx, cy = ax + (bx - ax) * t, ay + (by - ay) * t
                d.append(f"L{n(cx - ux * half)} {n(cy - uy * half)}M{n(cx + ux * half)} {n(cy + uy * half)}")
                self.mid.append(self.text(cx, cy, label, "m"))
                stub = min(t, 1 - t) * length - half
                if stub < 10:
                    self._warn(f"arrow label {label!r} leaves a {stub:.0f}px stub")
            d.append(f"L{n(ex)} {n(ey)}")
            if i < last:
                cx2, cy2 = pts[i + 2]
                l2 = abs(cx2 - bx) + abs(cy2 - by)
                r2 = min(CORNER, l2 / 2)
                d.append(f"Q{n(bx)} {n(by)} {n(bx + (cx2 - bx) / l2 * r2)} {n(by + (cy2 - by) / l2 * r2)}")
            elif head:
                px, py = -uy * HEAD_W, ux * HEAD_W
                self.mid.append(
                    f'<path class="h{head_cls}" d="M{n(bx)} {n(by)}L{n(ex + px)} {n(ey + py)}L{n(ex - px)} {n(ey - py)}Z"/>'
                )
        self.mid.insert(0, f'<path class="{"e d" if dashed else "e"}{line_cls}" d="{"".join(d)}"/>')
        for x, y in pts:
            self._extend(x, y)

    def caption(self, cx: float, cy: float, label: str, anchor: str = "middle") -> None:
        """
        A free-standing muted label, for example under a loop arrow.

        Parameters
        ----------
        cx:
            X of the anchor point.
        cy:
            Y of the vertical center.
        label:
            The text.
        anchor:
            `middle`, `start` or `end`: how the text is aligned to `cx`.
        """
        self.mid.append(self.text(cx, cy, label, "m", anchor))

    def junction(self, x: float, y: float) -> None:
        """
        A dot where an arrow branches off another one, so the branch does not read as a crossing.

        Parameters
        ----------
        x:
            X of the dot's center.
        y:
            Y of the dot's center.
        """
        self.mid.append(f'<circle class="h" cx="{n(x)}" cy="{n(y)}" r="3"/>')

    # -- data -------------------------------------------------------------
    #
    # Marks stand for data: bars, cells, dots and ticks. They are gray, in
    # three tones, or in an accent for the one thing the diagram points at.
    # `tone` is `muted` (data at rest), `mark` (data), `strong` (lit data, or a
    # cursor), or a key of `style.ACCENTS`.

    def _tone(self, tone: str, kind: str) -> str:
        if tone in GRAYS:
            return f"{kind}{GRAYS[tone]}"
        if tone not in s.ACCENTS:
            raise ValueError(f"unknown tone {tone!r}")
        self.used.add(f"accent-{tone}")
        return f"{kind}-{tone}"

    def box(
        self,
        x: float,
        y: float,
        w: float,
        h: float,
        *,
        tight: bool = False,
        dashed: bool = False,
        accent: str | None = None,
    ) -> None:
        """
        A raised box without a label of its own: a chunk, a lane, a band, a panel.

        `tight` gives it the small corner radius of a box drawn tight around
        marks, such as a chunk around its samples.

        Parameters
        ----------
        x:
            Left edge.
        y:
            Top edge.
        w:
            Width.
        h:
            Height.
        tight:
            Use the small corner radius.
        dashed:
            Draw a dashed outline.
        accent:
            Key of `style.ACCENTS` to draw the box in, or `None` for gray.
        """
        cls = "n"
        if dashed:
            cls += " d"
            self.used.add("dashed")
        if accent:
            cls += f" a-{accent}"
            self.used.add(f"accent-{accent}")
        radius = s.TIGHT_RADIUS if tight else s.BOX_RADIUS
        self.back.append(f'<rect class="{cls}" x="{n(x)}" y="{n(y)}" width="{n(w)}" height="{n(h)}" rx="{radius}"/>')
        self._extend(x + w, y + h)

    def icon(self, x: float, y: float, paths: tuple[str, ...], *, accent: str | None = None) -> None:
        """
        An icon on a raised tile, `ICON` px square.

        `paths` are SVG path data drawn as strokes on a 24 × 24 grid, like the
        icons of the website's icon set.

        Parameters
        ----------
        x:
            Left edge of the tile.
        y:
            Top edge of the tile.
        paths:
            SVG path data strings, one per stroke.
        accent:
            Key of `style.ACCENTS` to draw the icon in, or `None` for gray.
        """
        self.box(x, y, ICON, ICON, accent=accent)
        self.used.add("icon")
        cls = "ic" + (" " + self._tone(accent, "r") if accent else "")
        inset = (ICON - ICON_GLYPH) / 2
        body = "".join(f'<path d="{d}"/>' for d in paths)
        self.front.append(
            f'<g class="{cls}" transform="translate({n(x + inset)} {n(y + inset)}) scale({ICON_GLYPH / 24})">{body}</g>'
        )

    def mark(self, x: float, y: float, w: float, h: float = s.BAR, tone: str = "mark") -> None:
        """
        A bar or a cell. Bars are `style.BAR` tall, wherever they are drawn.

        Parameters
        ----------
        x:
            Left edge.
        y:
            Top edge.
        w:
            Width.
        h:
            Height.
        tone:
            `muted`, `mark`, `strong` or a key of `style.ACCENTS`.
        """
        self.top.append(
            f'<rect class="{self._tone(tone, "k")}" x="{n(x)}" y="{n(y)}" width="{n(w)}" height="{n(h)}" '
            f'rx="{s.MARK_RADIUS}"/>'
        )
        self._extend(x + w, y + h)

    def dot(self, cx: float, cy: float, tone: str = "mark", *, r: float = 4, hollow: bool = False) -> None:
        """
        A sample at a point in time. A hollow dot is where a value is read, not where it was logged.

        Parameters
        ----------
        cx:
            X of the center.
        cy:
            Y of the center.
        tone:
            `muted`, `mark`, `strong` or a key of `style.ACCENTS`.
        r:
            Radius.
        hollow:
            Draw an outline instead of a filled dot.
        """
        cls = self._tone(tone, "r") + " hd" if hollow else self._tone(tone, "k")
        if hollow:
            self.used.add("hollow")
        self.top.append(f'<circle class="{cls}" cx="{n(cx)}" cy="{n(cy)}" r="{n(r)}"/>')
        self._extend(cx + r, cy + r)

    def line(
        self, pts: list[tuple[float, float]], tone: str = "mark", *, dashed: bool = False, dotted: bool = False
    ) -> None:
        """
        A straight polyline without an arrowhead: a guide, a cursor, a bracket.

        Parameters
        ----------
        pts:
            Points of the polyline.
        tone:
            `muted`, `mark`, `strong` or a key of `style.ACCENTS`.
        dashed:
            Draw a dashed line.
        dotted:
            Draw a dotted line.
        """
        cls = "e " + self._tone(tone, "r")
        if dashed:
            cls += " d"
            self.used.add("dashed")
        if dotted:
            cls += " p"
            self.used.add("dotted")
        d = "M" + "L".join(f"{n(x)} {n(y)}" for x, y in pts)
        self.mid.append(f'<path class="{cls}" d="{d}"/>')
        for x, y in pts:
            self._extend(x, y)

    def leader(self, pts: list[tuple[float, float]]) -> None:
        """A line from an annotation to the thing it names, ending in a small dot on that thing."""
        self.line(pts, "muted")
        x, y = pts[-1]
        self.top.append(f'<circle class="k{GRAYS["mark"]}" cx="{n(x)}" cy="{n(y)}" r="2"/>')

    def label(self, x: float, y: float, text: str, *, anchor: str = "start", tone: str = "text") -> None:
        """
        Free-standing text, vertically centered on `y`.

        `tone` is `text`, `muted`, or a key of `style.ACCENTS`.

        Parameters
        ----------
        x:
            X of the anchor point.
        y:
            Y of the vertical center.
        text:
            The label, in the label markup of `parse_label`.
        anchor:
            `middle`, `start` or `end`: how the text is aligned to `x`.
        tone:
            `text`, `muted` or a key of `style.ACCENTS`.
        """
        if tone == "text":
            cls = ""
        elif tone == "muted":
            cls = "m"
        else:
            cls = f"t-{tone}"
            self.used.add(f"accent-{tone}")
        self.top.append(self.text(x, y, text, cls, anchor))

    # -- output -----------------------------------------------------------

    def size(self) -> tuple[int, int]:
        """The size of the SVG: the content and its margin."""
        return round(self.w) + 2 * s.MARGIN, round(self.h) + 2 * s.MARGIN

    def render(self) -> str:
        w, h = self.size()
        if w > s.MAX_W:
            self._warn(f"{w} wide, max is {s.MAX_W}")
        css = [
            s.font_face_css(),
            f".n{{fill:{s.RAISED};stroke:{s.NODE_STROKE}}}",
            f".g{{fill:none;stroke:{s.BORDER}}}",
            ".o{fill:none}",
            f".n.o{{stroke:{s.NODE_STROKE}}}.g.o,.o{{stroke:{s.BORDER}}}",
            f".e{{fill:none;stroke:{s.MARK};stroke-linecap:round;stroke-linejoin:round}}",
            f".h{{fill:{s.MARK}}}",
            f".k0{{fill:{s.MARK_MUTED}}}.k1{{fill:{s.MARK}}}.k2{{fill:{s.MARK_STRONG}}}",
            f".e.r0,.r0{{fill:none;stroke:{s.MARK_MUTED}}}.r1{{fill:none;stroke:{s.MARK}}}",
            f".e.r2,.r2{{fill:none;stroke:{s.MARK_STRONG}}}",
            f"text{{font-family:{s.SANS};font-size:{s.FS}px;text-anchor:middle;fill:{s.TEXT}}}",
            f".m{{fill:{s.TEXT_MUTED}}}",
            ".l{text-anchor:start}",
        ]
        # Rules are only emitted when used, so a new rule does not change the
        # content hash (and so the URL) of diagrams that do not use it.
        if "code" in self.used:
            css.append(f".c{{font-family:{s.MONO};font-size:{s.CODE_FS}px}}")
        if "end" in self.used:
            css.append(".r{text-anchor:end}")
        if "dashed" in self.used:
            css.append(".d{stroke-dasharray:4 3}")
        if "dotted" in self.used:
            css.append(".p{stroke-dasharray:1 3}")
        if "dotted-group" in self.used:
            css.append(f".gp,.gp.o{{stroke:{s.MARK};stroke-dasharray:1 3;stroke-linecap:round}}")
        if "process" in self.used:
            css.append(f".pr{{fill:none;stroke:{s.MARK};stroke-width:1.5}}")
        if "icon" in self.used:
            # The width is in the 24 px grid of the icon, which is scaled down to `ICON_GLYPH`.
            # Before the accents, so an accent recolors the icon.
            css.append(f".ic{{fill:none;stroke:{s.TEXT};stroke-width:1.8;stroke-linecap:round;stroke-linejoin:round}}")
        for name, (mark, text) in s.ACCENTS.items():
            if f"accent-{name}" in self.used:
                css.append(
                    f".a-{name},.a-{name}.o{{stroke:{text}}}.t-{name},.t-{name} .c{{fill:{text}}}"
                    f".k-{name}{{fill:{mark}}}.e.r-{name},.r-{name}{{fill:none;stroke:{mark}}}"
                )
            if f"highlight-{name}" in self.used:
                css.append(f".x-{name}{{fill:{mark}}}")
        if "hollow" in self.used:
            # Filled like the page, so a line behind a hollow dot does not show through it.
            css.append(f"circle.hd{{fill:{s.PAGE}}}")
        # The half-pixel offset puts 1 px strokes on whole pixels.
        return (
            f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" '
            f'viewBox="0 0 {w} {h}" role="img">'
            f"<title>{escape(self.title)}</title>"
            f"<style>{''.join(css)}</style>"
            f'<g transform="translate({s.MARGIN - 0.5} {s.MARGIN - 0.5})">'
            + "".join(self.back)
            + "".join(self.mid)
            + "".join(self.front)
            + "".join(self.top)
            + "</g></svg>\n"
        )
