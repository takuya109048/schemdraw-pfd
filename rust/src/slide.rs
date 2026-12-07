//! Slide mode: a sheet sized to paste into a 16:9 PowerPoint slide (see the
//! Python tool's ``slide`` module, which this follows statement by
//! statement).
//!
//! The sheet is fitted to the body area of a slide below its title --
//! ``full``: 12.3 x 5.3 inches, ``half``: one of two columns, 6.0 x 5.3
//! inches -- with compact equipment, no frame, specification rows or
//! revision legend, folded into the rows that draw it largest, and its
//! texts 10 pt on the slide (or shrunk with the sheet, with a warning unless
//! they come out less than `SLIDE_FONT_TOL` short).

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};

use crate::elements::Library;
use crate::error::Result;
use crate::model::{Diagram, Flowsheet};
use crate::pyval;
use crate::render::{Item, PT_PER_UNIT, Scene, Seg, scene_opts, seg_json, text_width};
use crate::style::Theme;

/// The body area of a 16:9 slide (13.33 x 7.5 in) below the title, in inches.
pub fn slide_area(mode: &str) -> Option<(f64, f64)> {
    match mode {
        "full" => Some((12.3, 5.3)),
        "half" => Some((6.0, 5.3)),
        _ => None,
    }
}

pub const SLIDE_FONTSIZE: f64 = 10.0;
/// pt the texts may come out short of the target without a warning
pub const SLIDE_FONT_TOL: f64 = 0.05;
pub const SLIDE_ROW_GAP: i64 = 3;
pub const MAX_FOLD: usize = 4;
pub const FOLD_GAIN: f64 = 1.02;
pub const INCH_PER_UNIT: f64 = PT_PER_UNIT / 72.0;
pub const PNG_DPI: f64 = 200.0;

/// The slide look: a thin margin, a transparent background.
pub fn slide_theme() -> Theme {
    Theme {
        margin: 0.5,
        background: "none".into(),
        ..Theme::default()
    }
}

/// Parameter -> (smallest, default, step) of the element types that come
/// in sizes.
fn compact(kind: &str) -> &'static [(&'static str, (i64, i64, i64))] {
    match kind {
        "vertical_drum" => &[("width", (4, 6, 2)), ("height", (7, 10, 1))],
        "column" => &[("height", (14, 20, 1))],
        "reactor" => &[("width", (4, 6, 2)), ("height", (8, 10, 1))],
        "tank" => &[("width", (6, 8, 2)), ("height", (6, 8, 1))],
        "horizontal_drum" => &[("length", (6, 8, 2))],
        "heat_exchanger" => &[("length", (8, 12, 2))],
        "air_cooler" => &[("length", (6, 8, 2))],
        "furnace" => &[("width", (6, 8, 2)), ("height", (10, 12, 1))],
        "filter_housing" => &[("height", (9, 10, 1))],
        _ => &[],
    }
}

fn flag_text_em() -> f64 {
    0.8 * Theme::default().fontsize / PT_PER_UNIT
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// Id -> the ports the lines (the revisions' included) name on it.
fn port_refs(d: &Map<String, Value>) -> HashMap<String, HashSet<String>> {
    let mut refs: HashMap<String, HashSet<String>> = HashMap::new();
    let mut lines: Vec<&Value> = Vec::new();
    if let Some(Value::Array(a)) = d.get("connections") {
        lines.extend(a);
    }
    if let Some(Value::Array(revs)) = d.get("revisions") {
        for r in revs {
            if let Some(Value::Array(a)) = r.get("connections") {
                lines.extend(a);
            }
        }
    }
    for c in lines {
        for key in ["from", "to"] {
            if let Some(Value::String(end)) = c.get(key) {
                if let Some((i, p)) = end.split_once('.') {
                    refs.entry(i.to_string()).or_default().insert(p.to_string());
                }
            }
        }
    }
    refs
}

/// The compact sizes of an item to try, smallest first.
fn sizes(kind: &str, given: &Map<String, Value>) -> Vec<Vec<(&'static str, i64)>> {
    if kind == "connector" {
        if given.contains_key("length") {
            return Vec::new();
        }
        let text = match given.get("text") {
            None => String::new(),
            Some(v) => pyval::str(v),
        };
        let need = if text.is_empty() {
            0.0
        } else {
            text_width(&text, flag_text_em()) + 1.6
        };
        let length = 4i64.max(2 * (need / 2.0).ceil() as i64);
        return if length < 6 {
            vec![vec![("length", length)]]
        } else {
            Vec::new()
        };
    }
    let steps = compact(kind);
    if steps.is_empty() {
        return Vec::new();
    }
    let mut combos: Vec<Vec<(&'static str, i64)>> = vec![Vec::new()];
    for &(name, (a, b, c)) in steps {
        let mut top = b;
        if let Some(Value::Number(n)) = given.get(name) {
            if let Some(v) = n.as_f64() {
                top = top.max(v.trunc() as i64);
            }
        }
        let mut next = Vec::new();
        for combo in &combos {
            let mut v = a;
            while v <= top {
                let mut c2 = combo.clone();
                c2.push((name, v));
                next.push(c2);
                v += c;
            }
        }
        combos = next;
    }
    combos.sort_by_key(|c| {
        (
            c.iter().map(|(_, v)| v).sum::<i64>(),
            c.iter().map(|(_, v)| *v).collect::<Vec<_>>(),
        )
    });
    combos
}

/// Element ``e`` at the smallest compact size that builds and keeps every
/// port its lines name; ``e`` itself if none does.
fn compact_element(
    e: &Map<String, Value>,
    refs: &HashMap<String, HashSet<String>>,
    library: &Library,
    custom: &HashSet<String>,
) -> Map<String, Value> {
    let kind = e.get("type").and_then(Value::as_str).unwrap_or("");
    if custom.contains(kind) || truthy(e.get("ports")) {
        return e.clone();
    }
    let given = match e.get("params") {
        Some(Value::Object(p)) => p.clone(),
        _ => Map::new(),
    };
    let none = HashSet::new();
    let id = e.get("id").and_then(Value::as_str).unwrap_or("");
    let need = refs.get(id).unwrap_or(&none);
    for size in sizes(kind, &given) {
        let mut params = given.clone();
        for (k, v) in size {
            params.insert(k.into(), Value::from(v));
        }
        let Ok(geo) = library.build(kind, &params) else {
            continue;
        };
        if need.iter().all(|p| geo.ports.contains_key(p)) {
            let mut out = e.clone();
            out.insert("params".into(), Value::Object(params));
            return out;
        }
    }
    e.clone()
}

fn without(m: &Map<String, Value>, key: &str) -> Map<String, Value> {
    let mut out = m.clone();
    out.shift_remove(key);
    out
}

/// A line with the descriptions of its inline items left out.
fn plain_line(c: &Value) -> Value {
    let Some(o) = c.as_object() else {
        return c.clone();
    };
    let Some(Value::Array(items)) = o.get("inline") else {
        return c.clone();
    };
    let items: Vec<Value> = items
        .iter()
        .map(|i| match i {
            Value::Object(m) => Value::Object(without(m, "desc")),
            _ => i.clone(),
        })
        .collect();
    let mut out = o.clone();
    out.insert("inline".into(), Value::Array(items));
    Value::Object(out)
}

/// The JSON spec ``d`` as slide mode draws it: compact equipment, no
/// descriptions and no frozen sheet.
pub fn slide_spec(d: &Map<String, Value>, library: &Library) -> Map<String, Value> {
    let refs = port_refs(d);
    let mut custom = HashSet::new();
    if let Some(Value::Array(cs)) = d.get("custom_elements") {
        for c in cs {
            custom.insert(c.get("name").and_then(Value::as_str).unwrap_or("").to_string());
        }
    }
    let element = |e: &Value| -> Value {
        match e.as_object() {
            Some(m) => Value::Object(without(&compact_element(m, &refs, library, &custom), "desc")),
            None => e.clone(),
        }
    };
    let elements = |v: Option<&Value>| -> Value {
        Value::Array(match v {
            Some(Value::Array(a)) => a.iter().map(element).collect(),
            _ => Vec::new(),
        })
    };
    let lines = |v: Option<&Value>| -> Value {
        Value::Array(match v {
            Some(Value::Array(a)) => a.iter().map(plain_line).collect(),
            _ => Vec::new(),
        })
    };
    let mut out = without(&without(d, "frozen"), "slide");
    out.insert("elements".into(), elements(d.get("elements")));
    out.insert("connections".into(), lines(d.get("connections")));
    let mut revisions = Vec::new();
    if let Some(Value::Array(revs)) = d.get("revisions") {
        for r in revs {
            let Some(r) = r.as_object() else {
                revisions.push(r.clone());
                continue;
            };
            let mut r = r.clone();
            if r.contains_key("elements") {
                let v = elements(r.get("elements"));
                r.insert("elements".into(), v);
            }
            if r.contains_key("connections") {
                let v = lines(r.get("connections"));
                r.insert("connections".into(), v);
            }
            if let Some(Value::Array(changes)) = r.get("change") {
                let kept: Vec<Value> = changes
                    .iter()
                    .filter_map(|ch| match ch {
                        Value::Object(m) => {
                            let m = without(m, "desc");
                            m.keys().any(|k| k != "id").then_some(Value::Object(m))
                        }
                        _ => Some(ch.clone()),
                    })
                    .collect();
                r.insert("change".into(), Value::Array(kept));
            }
            revisions.push(Value::Object(r));
        }
    }
    if !revisions.is_empty() {
        out.insert("revisions".into(), Value::Array(revisions));
    }
    out
}

/// What the scene draws, texts included, as x0, y0, x1, y1.
pub fn extent(sc: &Scene) -> (f64, f64, f64, f64) {
    let (mut xs, mut ys): (Vec<f64>, Vec<f64>) = (Vec::new(), Vec::new());
    for g in &sc.groups {
        for it in &g.items {
            match it {
                Item::Shape(crate::geometry::Shape::Poly(p)) => {
                    for &(x, y) in &p.points {
                        xs.push(x);
                        ys.push(y);
                    }
                }
                Item::Shape(crate::geometry::Shape::Ell(e)) => {
                    xs.extend([e.cx - e.rx, e.cx + e.rx]);
                    ys.extend([e.cy - e.ry, e.cy + e.ry]);
                }
                Item::Seg(Seg::Line { path, .. }) => {
                    for &(x, y) in path {
                        xs.push(x);
                        ys.push(y);
                    }
                }
                Item::Seg(Seg::Text {
                    xy,
                    text,
                    align,
                    fontsize,
                    ..
                }) => {
                    let em = fontsize / PT_PER_UNIT;
                    let w = text_width(text, em);
                    let h = em * (1.0 + 1.2 * text.matches('\n').count() as f64);
                    let x0 = match align.0.as_str() {
                        "left" => xy.0,
                        "right" => xy.0 - w,
                        _ => xy.0 - w / 2.0,
                    };
                    let y0 = match align.1.as_str() {
                        "bottom" => xy.1,
                        "top" => xy.1 - h,
                        _ => xy.1 - h / 2.0,
                    };
                    xs.extend([x0, x0 + w]);
                    ys.extend([y0, y0 + h]);
                }
                Item::Seg(_) => {}
            }
        }
    }
    let min = |v: &[f64]| v.iter().cloned().fold(f64::INFINITY, f64::min);
    let max = |v: &[f64]| v.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    (min(&xs), min(&ys), max(&xs), max(&ys))
}

/// A sheet fitted to a slide area.
pub struct Slide {
    pub mode: String,
    pub diagram: Diagram,
    pub scene: Scene,
    pub boxed: (f64, f64, f64, f64),
    pub scale: f64,
    pub fontsize: f64,
    pub rows: usize,
}

/// A copy of ``fs`` as slide mode lays it out.
pub fn slide_sheet(fs: &Flowsheet) -> Result<Flowsheet> {
    let d = fs.to_dict()?;
    let spec = slide_spec(d.as_object().unwrap(), &fs.library);
    let mut sheet = Flowsheet::from_dict(&spec)?;
    sheet.line_styles = fs.line_styles.clone();
    sheet.bend_cost = fs.bend_cost;
    sheet.jobs = fs.jobs;
    sheet.row_gap = SLIDE_ROW_GAP;
    Ok(sheet)
}

fn fit(ext: (f64, f64, f64, f64), area: (f64, f64)) -> f64 {
    (area.0 / (ext.2 - ext.0)).min(area.1 / (ext.3 - ext.1))
}

/// Lay ``fs`` out for slide area ``mode`` and fit it (texts ``fontsize`` pt
/// on the slide, default 10).
pub fn build_slide(
    fs: &Flowsheet,
    mode: &str,
    until: Option<&str>,
    highlight: &str,
    since: Option<&str>,
    label: bool,
    fontsize: Option<f64>,
) -> Result<Slide> {
    let area = slide_area(mode).ok_or_else(|| {
        crate::Error::Value(format!(
            "slide must be one of ('full', 'half'), got {}",
            pyval::str_repr(mode)
        ))
    })?;
    let target = fontsize.unwrap_or(SLIDE_FONTSIZE);
    let theme = slide_theme();
    let mut sheet = slide_sheet(fs)?;
    let draw = |d: &Diagram, size: f64| {
        scene_opts(
            d,
            label,
            Some(size),
            false,
            Some(theme.clone()),
            highlight,
            since,
            false,
        )
    };
    let folds: Vec<Option<usize>> = if sheet.layout == "flow" && sheet.rows == "auto" {
        let mut f = vec![Some(1), None];
        f.extend((2..=MAX_FOLD).map(Some));
        f
    } else {
        vec![None]
    };
    let mut best: Option<(f64, Diagram, Scene, usize)> = None;
    let mut seen: Vec<Vec<HashSet<String>>> = Vec::new();
    for k in folds {
        sheet.fold = k;
        let plan = sheet.row_plan()?;
        if seen.contains(&plan) {
            continue;
        }
        let rows = plan.len().max(1);
        seen.push(plan);
        let d = sheet.build_until(4, true, until)?;
        let sc = draw(&d, theme.fontsize)?;
        let s = fit(extent(&sc), area);
        if best.as_ref().is_none_or(|b| s > b.0 * FOLD_GAIN) {
            best = Some((s, d, sc, rows));
        }
    }
    let (s, mut d, mut sc, rows) = best.unwrap();
    let mut size = target * INCH_PER_UNIT / s;
    let scale;
    let shown;
    if size >= theme.fontsize {
        size = theme.fontsize;
        scale = s;
        shown = size * scale / INCH_PER_UNIT;
        if target - shown >= SLIDE_FONT_TOL {
            d.warnings.push(format!(
                "slide: the sheet does not fit the {mode} area ({} x {} in) with {} pt texts; shrunk to {:.1} pt",
                area.0, area.1, target, shown
            ));
        }
    } else {
        sc = draw(&d, size)?;
        scale = s.min(fit(extent(&sc), area));
        shown = size * scale / INCH_PER_UNIT;
    }
    let (x0, y0, x1, y1) = extent(&sc);
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (hw, hh) = (area.0 / scale / 2.0, area.1 / scale / 2.0);
    let boxed = (cx - hw, cy - hh, cx + hw, cy + hh);
    sc.bounds = boxed;
    sc.slide = Some(area);
    Ok(Slide {
        mode: mode.into(),
        diagram: d,
        scene: sc,
        boxed,
        scale,
        fontsize: shown,
        rows,
    })
}

impl Slide {
    /// The invisible box the Python tool draws round the area (its extent).
    pub fn box_seg(&self) -> Seg {
        let (x0, y0, x1, y1) = self.boxed;
        Seg::Line {
            path: vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)],
            color: Some("none".into()),
            lw: Some(0.0),
            ls: None,
            arrow: None,
            arrowwidth: 0.15,
            arrowlength: 0.25,
        }
    }

    /// Placement, routes, warnings, drawing and fit as the Python slide
    /// snapshot tests list them (``tests/snapshots/slide``).
    pub fn snapshot(&self) -> Value {
        let d = &self.diagram;
        let mut drawing: Vec<Value> = self
            .scene
            .groups
            .iter()
            .map(|g| Value::Array(g.segs().iter().map(seg_json).collect()))
            .collect();
        drawing.push(Value::Array(vec![seg_json(&self.box_seg())]));
        let pts = |v: &[(f64, f64)]| Value::Array(v.iter().map(|&(x, y)| json!([x, y])).collect());
        json!({
            "placed": d.placed.iter().map(|p| json!([p.id, p.x, p.y, p.geo.width, p.geo.height])).collect::<Vec<_>>(),
            "routes": d.routes.iter().map(|(c, r)| json!([c.src, c.dst, c.kind, pts(&r.points)])).collect::<Vec<_>>(),
            "warnings": d.warnings,
            "drawing": drawing,
            "slide": {
                "mode": self.mode,
                "rows": self.rows,
                "box": [self.boxed.0, self.boxed.1, self.boxed.2, self.boxed.3],
                "scale": self.scale,
                "fontsize": self.fontsize,
            },
        })
    }
}
