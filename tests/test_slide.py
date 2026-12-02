"""Slide mode (``--slide full`` / ``half``): a sheet fitted to a 16:9 slide.

The slide snapshots (``tests/snapshots/slide/``) hold the placement, routes,
warnings and drawing of each sheet in each slide area, and the fit (rows,
box, scale, text size).  Regenerate after an intended change with::

    PFD_UPDATE_SNAPSHOTS=1 pytest tests/test_slide.py
"""

import json
import re
from functools import cache
from pathlib import Path

import pytest
from conftest import CASES, check_snapshot

import schemdraw_pfd.render as render
from schemdraw_pfd import Flowsheet
from schemdraw_pfd._vendor import schemdraw
from schemdraw_pfd.flow import FlowPlan, fold_rows
from schemdraw_pfd.slide import (
    SLIDE_AREAS,
    SLIDE_FONT_TOL,
    SLIDE_FONTSIZE,
    Slide,
    build_slide,
    draw_slide,
    slide_spec,
)

SNAPSHOTS = Path(__file__).parent / "snapshots" / "slide"
SHEETS = {
    "slide_full": CASES / "layout" / "slide_full.json",
    "slide_half": CASES / "layout" / "slide_half.json",
    "feed_heating": Path("examples/feed_heating.json"),
    "loading_station": Path("examples/loading_station.json"),
}


@cache
def fitted(name: str, mode: str) -> Slide:
    return build_slide(Flowsheet.from_json(SHEETS[name]), mode)


def _plain(v):
    if isinstance(v, float):
        return round(v, 6)
    if isinstance(v, dict):
        return {str(k): _plain(x) for k, x in sorted(v.items())}
    if isinstance(v, (list, tuple)):
        return [_plain(x) for x in v]
    if isinstance(v, (int, str, bool)) or v is None:
        return v
    try:
        return [_plain(x) for x in v]
    except TypeError:
        return str(v)


def slide_snapshot(sl: Slide, monkeypatch) -> dict:
    """What a fitted sheet draws, as plain JSON data."""
    shapes: list = []
    init = render._Shapes.__init__

    def record(self, segments, **kw):
        shapes.append([[type(s).__name__, _plain(vars(s))] for s in segments])
        init(self, segments, **kw)

    with monkeypatch.context() as m:
        m.setattr(render._Shapes, "__init__", record)
        m.setattr(schemdraw.Drawing, "save", lambda *a, **k: None)
        draw_slide(sl, "unused.png")
    d = sl.diagram
    data = {
        "placed": [[p.id, p.x, p.y, p.geo.width, p.geo.height] for p in d.placed],
        "routes": [
            [c.src, c.dst, c.kind, [[round(x, 6), round(y, 6)] for x, y in r.points]]
            for c, r in d.routes
        ],
        "warnings": d.warnings,
        "drawing": shapes,
        "slide": {
            "mode": sl.mode,
            "rows": sl.rows,
            "box": [round(v, 6) for v in sl.box],
            "scale": round(sl.scale, 6),
            "fontsize": round(sl.fontsize, 6),
        },
    }
    return json.loads(json.dumps(data))


@pytest.mark.parametrize("mode", sorted(SLIDE_AREAS))
@pytest.mark.parametrize("name", sorted(SHEETS))
def test_slide_is_unchanged(name, mode, monkeypatch):
    actual = slide_snapshot(fitted(name, mode), monkeypatch)
    check_snapshot(actual, SNAPSHOTS / f"{name}_{mode}.json")


@pytest.mark.parametrize("mode", sorted(SLIDE_AREAS))
@pytest.mark.parametrize("name", sorted(SHEETS))
def test_slide_fills_its_area(name, mode):
    """The box has the area's shape; the texts are the slide size (or just
    short of it), or the sheet was shrunk (with a warning) to fit."""
    sl = fitted(name, mode)
    w, h = SLIDE_AREAS[mode]
    x0, y0, x1, y1 = sl.box
    assert (x1 - x0) * sl.scale == pytest.approx(w)
    assert (y1 - y0) * sl.scale == pytest.approx(h)
    shrunk = [m for m in sl.diagram.warnings if m.startswith("slide:")]
    if shrunk:
        assert sl.fontsize <= SLIDE_FONTSIZE - SLIDE_FONT_TOL
    else:
        assert sl.fontsize > SLIDE_FONTSIZE - SLIDE_FONT_TOL
        assert sl.fontsize <= SLIDE_FONTSIZE + 1e-9
    # no frame, no specification rows, no legend: only equipment and lines
    assert {g.kind for g in sl.scene.groups} <= {"equipment", "line"}


def test_slide_svg_is_sized_in_inches(tmp_path):
    out = tmp_path / "s.svg"
    Flowsheet.from_json(SHEETS["slide_full"]).render(out, slide="half")
    head = re.search(r"<svg\b[^>]*>", out.read_text("utf-8"))
    assert head is not None
    assert 'width="6in"' in head.group(0)
    assert 'height="5.3in"' in head.group(0)
    assert "viewBox=" in head.group(0)


def test_slide_from_the_spec_and_the_command_line(tmp_path):
    from schemdraw_pfd.cli import main

    out = tmp_path / "s.svg"
    assert main([str(SHEETS["slide_full"]), "-o", str(out)]) == 0
    assert 'width="12.3in"' in out.read_text("utf-8")[:2000]
    assert main([str(SHEETS["slide_full"]), "--slide", "half", "-o", str(out)]) == 0
    assert 'width="6in"' in out.read_text("utf-8")[:2000]


def test_slide_spec_compacts_and_keeps_ports():
    fs = Flowsheet.from_json(SHEETS["slide_full"])
    d = slide_spec(fs.to_dict(), fs.library)
    by_id = {e["id"]: e for e in d["elements"]}
    # V-1.n2 needs three head nozzles: width 4 has n0..n2
    assert by_id["V-1"]["params"] == {"width": 4, "height": 7}
    # the given length gives way to the smallest
    assert by_id["E-1"]["params"] == {"length": 8}
    assert by_id["FEED"]["params"]["length"] == 4
    assert all("desc" not in e for e in d["elements"])
    assert all("desc" not in i for c in d["connections"] for i in c.get("inline", []))


def test_slide_spec_keeps_a_size_a_port_needs():
    data = json.loads(SHEETS["feed_heating"].read_text("utf-8"))
    fs = Flowsheet.from_dict(data)
    d = slide_spec(fs.to_dict(), fs.library)
    tank = next(e for e in d["elements"] if e["id"] == "TK-1")
    assert tank["params"]["width"] == 6  # TK-1.n3 is on a 6 wide head


def test_slide_spec_drops_the_frozen_sheet_and_desc_only_changes():
    fs = Flowsheet.from_json(SHEETS["slide_half"])
    d = fs.to_dict()
    d["frozen"] = {"through": "base", "fingerprint": "x", "sheet": {}}
    out = slide_spec(d, fs.library)
    assert "frozen" not in out
    assert out["revisions"][0].get("change") == []


def test_fold_rows_cuts_in_front_of_main_items():
    plan = FlowPlan(order=[0, 1, 2, 3, 4, 5], main=[0, 1, 2, 3, 4, 5])
    widths = [2, 2, 2, 2, 2, 2]
    assert fold_rows(plan, widths, set(), 2) == [[0, 1, 2], [3, 4, 5]]
    assert fold_rows(plan, widths, set(), 3) == [[0, 1], [2, 3], [4, 5]]
    assert fold_rows(plan, widths, set(), 1) == [[0, 1, 2, 3, 4, 5]]
    side = FlowPlan(order=[0, 1, 2, 3], main=[0, 3])  # 1, 2: a branch
    assert fold_rows(side, [2, 2, 2, 2], set(), 2) == [[0, 1, 2], [3]]
