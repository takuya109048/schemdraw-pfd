"""Slide mode: a sheet sized to paste into a 16:9 PowerPoint slide.

A 16:9 slide is 13.33 x 7.5 inches; below its title the body leaves about
12.3 x 5.3 inches (``full``: one column across the slide) or 6.0 x 5.3
inches (``half``: one of two columns).  In slide mode the sheet is drawn to
fill that area, its texts at a fixed size on the slide (10 pt by default):

* **compact equipment**: vessels, towers, exchangers ... take the smallest
  size that still reads (:data:`COMPACT`; sizes the spec gives too) that
  keeps every port their lines name, and off-sheet flags are just long
  enough for their text;
* **no sheet furniture**: no frame, no specification rows and no revision
  legend (tags and revision colours stay), a thin margin and a narrow gap
  between folded rows;
* **folded to the area's shape**: a flow layout is tried as one row, folded
  by its major units (as usual) and folded into 2 to :data:`MAX_FOLD` rows of
  about equal width (see :func:`.flow.fold_rows`); the one drawn largest wins;
* **sized on the slide**: the SVG gets the area's size in inches, the
  drawing centred in it.  When the drawing would only fit with its texts
  smaller than the theme's proportion (20 pt to half an inch cell), it is
  shrunk as a whole -- texts too -- and a warning says to what size (none
  when they come out less than :data:`SLIDE_FONT_TOL` short of the target).

The spec turns slide mode on with ``"slide": "full"`` (or ``"half"``); the
command line's ``--slide`` overrides it.
"""

from __future__ import annotations

import math
import re
from dataclasses import dataclass, replace
from itertools import product
from pathlib import Path
from typing import TYPE_CHECKING, Any

from .elements import ElementLibrary
from .geometry import Ellipse, Polyline
from .render import PT_PER_UNIT, Scene, Stroke, Text, _text_width, configure, scene
from .style import DEFAULT_THEME, Theme

if TYPE_CHECKING:
    from .model import Diagram, Flowsheet

# body area of a 16:9 slide (13.33 x 7.5 in) below the title, in inches
SLIDE_AREAS: dict[str, tuple[float, float]] = {
    "full": (12.3, 5.3),  # one column across the slide
    "half": (6.0, 5.3),  # one of two columns
}
SLIDE_MODES = tuple(SLIDE_AREAS)
SLIDE_FONTSIZE = 10.0  # pt of the texts on the slide
SLIDE_FONT_TOL = 0.05  # pt the texts may come out short without a warning
SLIDE_ROW_GAP = 3  # cells between folded rows (no specification rows)
MAX_FOLD = 4  # most rows a flow is folded into
FOLD_GAIN = 1.02  # more rows must draw the sheet this much larger to win
INCH_PER_UNIT = PT_PER_UNIT / 72  # a drawing unit (cell) is half an inch
PNG_DPI = 200  # dots per inch of a PNG at its size on the slide
SLIDE_THEME = replace(DEFAULT_THEME, margin=0.5, background="none")

# the sizes of the element types that come in sizes: parameter -> (smallest,
# default, step).  Slide mode takes the smallest that keeps the item's ports.
COMPACT: dict[str, dict[str, tuple[int, int, int]]] = {
    "vertical_drum": {"width": (4, 6, 2), "height": (7, 10, 1)},
    "column": {"height": (14, 20, 1)},
    "reactor": {"width": (4, 6, 2), "height": (8, 10, 1)},
    "tank": {"width": (6, 8, 2), "height": (6, 8, 1)},
    "horizontal_drum": {"length": (6, 8, 2)},
    "heat_exchanger": {"length": (8, 12, 2)},
    "air_cooler": {"length": (6, 8, 2)},
    "furnace": {"width": (6, 8, 2), "height": (10, 12, 1)},
    "filter_housing": {"height": (9, 10, 1)},
}
FLAG_TEXT_EM = 0.8 * DEFAULT_THEME.fontsize / PT_PER_UNIT  # a flag's text height


# -- the spec ------------------------------------------------------------------
def _port_refs(d: dict[str, Any]) -> dict[str, set[str]]:
    """Id -> the ports the lines (the revisions' included) name on it."""
    refs: dict[str, set[str]] = {}
    lines = list(d.get("connections", []))
    for r in d.get("revisions", []):
        lines += r.get("connections", [])
    for c in lines:
        for end in (c.get("from"), c.get("to")):
            if isinstance(end, str) and "." in end:
                i, p = end.split(".", 1)
                refs.setdefault(i, set()).add(p)
    return refs


def _sizes(kind: str, given: dict[str, Any]) -> list[dict[str, Any]]:
    """The compact sizes of an item of type ``kind`` to try, smallest first:
    each size from its smallest up to its default or the size ``given``,
    whichever is larger (a flag: just long enough for its text)."""
    if kind == "connector":  # just long enough for its text
        if "length" in given:
            return []
        text = str(given.get("text", ""))
        need = _text_width(text, FLAG_TEXT_EM) + 1.6 if text else 0.0
        length = max(4, 2 * math.ceil(need / 2))
        return [{"length": length}] if length < 6 else []
    steps = COMPACT.get(kind, {})
    if not steps:
        return []
    names = list(steps)
    ranges = []
    for name, (a, b, c) in steps.items():
        top = b
        if isinstance(given.get(name), (int, float)):
            top = max(b, int(given[name]))
        ranges.append(range(a, top + 1, c))
    combos = [dict(zip(names, values)) for values in product(*ranges)]
    combos.sort(key=lambda c: (sum(c.values()), list(c.values())))
    return combos


def _compact(
    e: dict[str, Any],
    refs: dict[str, set[str]],
    library: ElementLibrary,
    custom: set[str],
) -> dict[str, Any]:
    """Element ``e`` at the smallest compact size (see :data:`COMPACT`; the
    spec's own sizes are for a full sheet and give way too) that builds and
    still has every port its lines name; ``e`` itself if none does."""
    kind = e.get("type", "")
    if kind in custom or e.get("ports"):
        return e
    given = e.get("params", {})
    need = refs.get(e.get("id", ""), set())
    for size in _sizes(kind, given):
        params = {**given, **size}
        try:
            geo = library.build(kind, params)
        except (ValueError, KeyError, TypeError):
            continue
        if need <= set(geo.ports):
            return {**e, "params": params}
    return e


def _plain_line(c: dict[str, Any]) -> dict[str, Any]:
    """A line with the descriptions of its inline items left out."""
    if "inline" not in c:
        return c
    items = [
        {k: v for k, v in i.items() if k != "desc"} if isinstance(i, dict) else i
        for i in c["inline"]
    ]
    return {**c, "inline": items}


def slide_spec(d: dict[str, Any], library: ElementLibrary) -> dict[str, Any]:
    """The JSON spec ``d`` as slide mode draws it: compact equipment (see
    :data:`COMPACT`), no descriptions (no specification rows) and no frozen
    sheet (a frozen sheet keeps the full-size layout; slide mode lays out
    anew).  ``library``: where the element types are looked up."""
    refs = _port_refs(d)
    custom = {c.get("name", "") for c in d.get("custom_elements", [])}

    def element(e: dict[str, Any]) -> dict[str, Any]:
        e = _compact(e, refs, library, custom)
        return {k: v for k, v in e.items() if k != "desc"}

    out = {k: v for k, v in d.items() if k not in ("frozen", "slide")}
    out["elements"] = [element(e) for e in d.get("elements", [])]
    out["connections"] = [_plain_line(c) for c in d.get("connections", [])]
    revisions = []
    for r in d.get("revisions", []):
        r = dict(r)
        if "elements" in r:
            r["elements"] = [element(e) for e in r["elements"]]
        if "connections" in r:
            r["connections"] = [_plain_line(c) for c in r["connections"]]
        if "change" in r:
            changes = [
                {k: v for k, v in ch.items() if k != "desc"} for ch in r["change"]
            ]
            r["change"] = [ch for ch in changes if set(ch) - {"id"}]
        revisions.append(r)
    if revisions:
        out["revisions"] = revisions
    return out


# -- fitting -------------------------------------------------------------------
def extent(sc: Scene) -> tuple[float, float, float, float]:
    """What the scene draws, texts included (their size estimated as in the
    specification rows), as x0, y0, x1, y1 in drawing units."""
    xs: list[float] = []
    ys: list[float] = []
    for g in sc.groups:
        for it in g.items:
            if isinstance(it, (Stroke, Polyline)):
                xs += [x for x, _ in it.points]
                ys += [y for _, y in it.points]
            elif isinstance(it, Ellipse):
                xs += [it.cx - it.rx, it.cx + it.rx]
                ys += [it.cy - it.ry, it.cy + it.ry]
            elif isinstance(it, Text):
                em = it.fontsize / PT_PER_UNIT
                w = _text_width(it.text, em)
                h = em * (1 + 1.2 * it.text.count("\n"))
                x0 = {"left": it.x, "right": it.x - w}.get(it.ha, it.x - w / 2)
                y0 = {"bottom": it.y, "top": it.y - h}.get(it.va, it.y - h / 2)
                xs += [x0, x0 + w]
                ys += [y0, y0 + h]
    return min(xs), min(ys), max(xs), max(ys)


@dataclass
class Slide:
    """A sheet fitted to a slide area.

    ``box``: the area in drawing units (x0, y0, x1, y1; the drawing centred
    in it), ``scale``: inches on the slide per drawing unit, ``fontsize``:
    the texts' size on the slide (pt), ``rows``: rows the flow is folded
    into."""

    mode: str
    diagram: Diagram
    scene: Scene
    box: tuple[float, float, float, float]
    scale: float
    fontsize: float
    rows: int

    @property
    def size(self) -> tuple[float, float]:
        """The area on the slide, in inches."""
        return SLIDE_AREAS[self.mode]


def slide_sheet(fs: Flowsheet) -> Flowsheet:
    """A copy of ``fs`` as slide mode lays it out (see :func:`slide_spec`)."""
    from .model import Flowsheet

    sheet = Flowsheet.from_dict(slide_spec(fs.to_dict(), fs.library), fs.library)
    sheet.line_styles = dict(fs.line_styles)
    sheet.bend_cost = fs.bend_cost
    sheet.jobs = fs.jobs
    sheet.row_gap = SLIDE_ROW_GAP
    return sheet


def _fit(ext: tuple[float, float, float, float], area: tuple[float, float]) -> float:
    """Inches per drawing unit that fit ``ext`` into ``area``."""
    return min(area[0] / (ext[2] - ext[0]), area[1] / (ext[3] - ext[1]))


def build_slide(
    fs: Flowsheet,
    mode: str,
    until: str | None = None,
    highlight: str = "all",
    since: str | None = None,
    label: bool = True,
    fontsize: float | None = None,
    theme: Theme | None = None,
) -> Slide:
    """Lay ``fs`` out for slide area ``mode`` (``full`` / ``half``) and fit
    it: texts ``fontsize`` pt on the slide (default :data:`SLIDE_FONTSIZE`).
    ``theme``: the look (default :data:`SLIDE_THEME`; its ``fontsize`` is
    the largest text size, in drawing points, the fit may use)."""
    if mode not in SLIDE_AREAS:
        raise ValueError(f"slide must be one of {SLIDE_MODES}, got {mode!r}")
    area = SLIDE_AREAS[mode]
    target = SLIDE_FONTSIZE if fontsize is None else fontsize
    theme = theme or SLIDE_THEME
    sheet = slide_sheet(fs)

    def draw(d: Diagram, size: float) -> Scene:
        return scene(d, label, size, False, theme, highlight, since, legend=False)

    folds: list[int | None] = [None]
    if sheet.layout == "flow" and sheet.rows == "auto":
        folds = [1, None, *range(2, MAX_FOLD + 1)]
    best: tuple[float, Diagram, Scene, int] | None = None
    seen: list[list[set[str]]] = []
    for k in folds:
        sheet.fold = k
        plan = sheet._row_plan()
        if plan in seen:
            continue
        seen.append(plan)
        d = sheet.build(until=until)
        sc = draw(d, theme.fontsize)
        s = _fit(extent(sc), area)
        if best is None or s > best[0] * FOLD_GAIN:
            best = (s, d, sc, max(len(plan), 1))
    assert best is not None
    s, d, sc, rows = best
    # drawing points for ``target`` pt on the slide at this scale
    size = target * INCH_PER_UNIT / s
    if size >= theme.fontsize:  # does not fit at the theme's proportion
        size, scale = theme.fontsize, s
        shown = size * scale / INCH_PER_UNIT
        if target - shown >= SLIDE_FONT_TOL:
            d.warnings = [
                *d.warnings,
                f"slide: the sheet does not fit the {mode} area "
                f"({area[0]:g} x {area[1]:g} in) with {target:g} pt texts; "
                f"shrunk to {shown:.1f} pt",
            ]
    else:
        sc = draw(d, size)
        scale = min(s, _fit(extent(sc), area))
        shown = size * scale / INCH_PER_UNIT
    x0, y0, x1, y1 = extent(sc)
    cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
    hw, hh = area[0] / scale / 2, area[1] / scale / 2
    box = (cx - hw, cy - hh, cx + hw, cy + hh)
    sc = replace(sc, bounds=box)
    return Slide(mode, d, sc, box, scale, shown, rows)


# -- output --------------------------------------------------------------------
def _inches(svg: str, size: tuple[float, float]) -> str:
    """The SVG's own width and height set to ``size`` inches (the viewBox
    kept, so the drawing scales to it)."""
    w, h = size
    head = re.search(r"<svg\b[^>]*>", svg)
    if head is None:
        return svg
    tag = re.sub(r'\swidth="[^"]*"', f' width="{w:g}in"', head.group(0), count=1)
    tag = re.sub(r'\sheight="[^"]*"', f' height="{h:g}in"', tag, count=1)
    return svg[: head.start()] + tag + svg[head.end() :]


def draw_slide(sl: Slide, path: str | Path) -> None:
    """Draw a fitted sheet to ``path`` (svg / png / pdf / xlsx).

    The SVG is the slide area's size in inches with a transparent
    background; a PNG has :data:`PNG_DPI` dots per inch of that size."""
    import matplotlib

    from ._vendor import schemdraw
    from .render import _segment, _Shapes

    sc = sl.scene
    if Path(path).suffix.lower() == ".xlsx":
        from .xlsx import write_xlsx

        write_xlsx(sc, path)
        return
    matplotlib.use("Agg")
    schemdraw.use("matplotlib")
    d = schemdraw.Drawing(show=False)
    configure(d, sc)
    d.config(margin=0)
    for g in sc.groups:
        d.add(_Shapes([_segment(i, g.color, g.dashed) for i in g.items]).at((0, 0)))
    x0, y0, x1, y1 = sl.box  # an invisible box: the drawing's extent
    corners = ((x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0))
    box = Stroke(corners, {"lw": 0, "color": "none"})
    d.add(_Shapes([_segment(box)]).at((0, 0)))
    dpi = PNG_DPI * sl.scale / INCH_PER_UNIT
    d.save(str(path), transparent=True, dpi=dpi)
    if Path(path).suffix.lower() == ".svg":
        p = Path(path)
        p.write_text(_inches(p.read_text("utf-8"), sl.size), "utf-8")
