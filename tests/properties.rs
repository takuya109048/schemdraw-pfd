//! Property, coverage, determinism, round-trip, and edge-case tests across
//! the case corpus and examples.

mod common;

use std::collections::HashSet;
use std::path::PathBuf;

use common::{json_files, repo};
use pfd::Flowsheet;
use pfd::elements::{CUSTOM_KEYS, LABEL_POSITIONS, ROTATIONS, STANDARD, UTILITY_POINTS, VALVE_KINDS};
use pfd::model::{CONNECTION_KEYS, Diagram, ELEMENT_KEYS, LAYOUTS, REVISION_KEYS, ROW_MODES, SLIDE_MODES, TOP_KEYS};
use pfd::netlist::{ANCHORS, CHANGE_KEYS, INLINE_KEYS};
use pfd::style::STYLE_KEYS;
use serde_json::Value;

type SheetKey = (
    Vec<(String, i64, i64)>,
    Vec<(String, String, String, Vec<(f64, f64)>)>,
    Vec<String>,
);

fn sheet_key(d: &Diagram) -> SheetKey {
    let mut placed: Vec<_> = d.placed.iter().map(|p| (p.id.clone(), p.x, p.y)).collect();
    placed.sort();
    let mut routes: Vec<_> = d
        .routes
        .iter()
        .map(|(c, r)| (c.src.clone(), c.dst.clone(), c.kind.clone(), r.points.clone()))
        .collect();
    routes.sort_by(|a, b| (&a.0, &a.1, &a.2).cmp(&(&b.0, &b.1, &b.2)));
    (placed, routes, d.warnings.clone())
}

fn valid_case_files() -> Vec<PathBuf> {
    let root = repo().join("tests/cases");
    let mut files = Vec::new();
    json_files(&root, &mut files);
    files.retain(|p| !p.starts_with(root.join("invalid")));
    files
}

#[test]
fn flow_layout_is_independent_of_declaration_order() {
    let mut specs = valid_case_files();
    specs.push(repo().join("examples/feed_heating.json"));
    specs.push(repo().join("examples/loading_station.json"));
    for path in specs {
        let text = std::fs::read_to_string(&path).unwrap();
        let mut val: Value = serde_json::from_str(&text).unwrap();
        let obj = val.as_object_mut().unwrap();
        if obj.get("layout").and_then(Value::as_str).unwrap_or("flow") != "flow" {
            continue;
        }
        if obj.contains_key("revisions") || obj.contains_key("frozen") {
            continue;
        }
        let orig = Flowsheet::from_dict(obj).unwrap().build(4, true).unwrap();
        if let Some(Value::Array(e)) = obj.get_mut("elements") {
            e.reverse();
        }
        if let Some(Value::Array(c)) = obj.get_mut("connections") {
            c.reverse();
        }
        let rev = Flowsheet::from_dict(obj).unwrap().build(4, true).unwrap();
        assert_eq!(sheet_key(&rev), sheet_key(&orig), "{}", path.display());
    }
}

#[test]
fn json_roundtrip_preserves_sheet() {
    for path in valid_case_files() {
        let text = std::fs::read_to_string(&path).unwrap();
        let fs1 = Flowsheet::from_json(&text).unwrap();
        let json1 = fs1.to_json().unwrap();
        let fs2 = Flowsheet::from_json(&json1).unwrap();
        let json2 = fs2.to_json().unwrap();
        assert_eq!(json1, json2, "round-trip drifted for {}", path.display());
    }
}

#[test]
fn parallel_builds_match_single_thread() {
    for rel in ["examples/loading_station.json", "examples/btx_fractionation.json"] {
        let text = std::fs::read_to_string(repo().join(rel)).unwrap();
        let mut one = Flowsheet::from_json(&text).unwrap();
        one.jobs = Some(1);
        let mut many = Flowsheet::from_json(&text).unwrap();
        many.jobs = Some(4);
        assert_eq!(
            sheet_key(&one.build(4, true).unwrap()),
            sheet_key(&many.build(4, true).unwrap()),
            "{rel}"
        );
    }
}

#[test]
fn valid_cases_and_examples_have_no_warnings_and_show_core_behaviours() {
    let mut behaviours: HashSet<&'static str> = HashSet::new();
    let mut all = valid_case_files();
    json_files(&repo().join("examples"), &mut all);
    for path in all {
        let text = std::fs::read_to_string(&path).unwrap();
        let fs = Flowsheet::from_json(&text).unwrap();
        let d = fs.build(4, true).unwrap();
        assert!(d.warnings.is_empty(), "{}: {:?}", path.display(), d.warnings);
        if d.rows.len() > 1 {
            behaviours.insert("folded into rows");
        }
        if d.placed.iter().any(|p| p.id.starts_with("_T_")) {
            behaviours.insert("automatic main pipe");
        }
        if d.crossings() > 0 {
            behaviours.insert("lines crossing");
        }
        if d.uturns > 0 {
            behaviours.insert("line around equipment");
        }
        for p in &d.placed {
            for q in &d.placed {
                if p.x < q.x + q.geo.width && q.x < p.x + p.geo.width && p.y > q.y {
                    behaviours.insert("items stacked on one column");
                }
            }
        }
    }
    let expected: HashSet<&'static str> = [
        "folded into rows",
        "automatic main pipe",
        "lines crossing",
        "line around equipment",
        "items stacked on one column",
    ]
    .into_iter()
    .collect();
    assert_eq!(behaviours, expected);
}

#[test]
fn cases_cover_every_standard_element_and_key() {
    let mut used: HashSet<String> = HashSet::new();
    for path in valid_case_files() {
        let text = std::fs::read_to_string(&path).unwrap();
        let data: Value = serde_json::from_str(&text).unwrap();
        let obj = data.as_object().unwrap();
        for k in obj.keys() {
            used.insert(format!("top:{k}"));
        }
        used.insert(format!(
            "layout:{}",
            obj.get("layout").and_then(Value::as_str).unwrap_or("omitted")
        ));
        used.insert(format!(
            "rows:{}",
            obj.get("rows").and_then(Value::as_str).unwrap_or("auto")
        ));
        used.insert(format!(
            "slide:{}",
            obj.get("slide").and_then(Value::as_str).unwrap_or("omitted")
        ));
        if let Some(Value::Object(kinds)) = obj.get("line_kinds") {
            for (_, st) in kinds {
                if let Some(o) = st.as_object() {
                    for k in o.keys() {
                        used.insert(format!("style:{k}"));
                    }
                }
            }
        }
        if let Some(Value::Array(customs)) = obj.get("custom_elements") {
            for c in customs {
                if let Some(o) = c.as_object() {
                    for k in o.keys() {
                        used.insert(format!("custom:{k}"));
                    }
                    let lp = o.get("label_pos").and_then(Value::as_str).unwrap_or("center");
                    used.insert(format!("label_pos:{lp}"));
                }
            }
        }
        fn record_item(used: &mut HashSet<String>, typ: &str, params: Option<&serde_json::Map<String, Value>>) {
            used.insert(format!("type:{typ}"));
            let rot = params
                .and_then(|p| p.get("rotation"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            used.insert(format!("rotation:{rot}"));
            let mir = params.and_then(|p| p.get("mirror")).is_some_and(pfd::pyval::truthy);
            used.insert(format!("mirror:{mir}"));
            if typ == "valve" {
                let vk = params
                    .and_then(|p| p.get("kind"))
                    .and_then(Value::as_str)
                    .unwrap_or("gate");
                used.insert(format!("valve_kind:{vk}"));
            }
            if typ == "utility" {
                let pt = params
                    .and_then(|p| p.get("point"))
                    .and_then(Value::as_str)
                    .unwrap_or("right");
                used.insert(format!("utility_point:{pt}"));
            }
        }
        if let Some(Value::Array(els)) = obj.get("elements") {
            for e in els {
                if let Some(o) = e.as_object() {
                    for k in o.keys() {
                        used.insert(format!("element:{k}"));
                    }
                    let typ = o.get("type").and_then(Value::as_str).unwrap_or("");
                    let params = o.get("params").and_then(Value::as_object);
                    record_item(&mut used, typ, params);
                }
            }
        }
        if let Some(Value::Array(conns)) = obj.get("connections") {
            for c in conns {
                if let Some(o) = c.as_object() {
                    for k in o.keys() {
                        used.insert(format!("conn:{k}"));
                    }
                    let anchor = o.get("anchor").and_then(Value::as_str).unwrap_or("auto");
                    used.insert(format!("anchor:{anchor}"));
                    if let Some(Value::Array(inlines)) = o.get("inline") {
                        for it in inlines {
                            match it {
                                Value::String(s) => record_item(&mut used, s, None),
                                Value::Object(io) => {
                                    for k in io.keys() {
                                        used.insert(format!("inline:{k}"));
                                    }
                                    let typ = io.get("type").and_then(Value::as_str).unwrap_or("");
                                    record_item(&mut used, typ, io.get("params").and_then(Value::as_object));
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        if let Some(Value::Array(revs)) = obj.get("revisions") {
            for r in revs {
                if let Some(o) = r.as_object() {
                    for k in o.keys() {
                        used.insert(format!("rev:{k}"));
                    }
                    if let Some(Value::Array(changes)) = o.get("change") {
                        for ch in changes {
                            if let Some(co) = ch.as_object() {
                                for k in co.keys() {
                                    used.insert(format!("change:{k}"));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let mut req: Vec<String> = Vec::new();
    req.extend(STANDARD.iter().map(|t| format!("type:{t}")));
    req.extend(TOP_KEYS.iter().map(|k| format!("top:{k}")));
    req.extend(ELEMENT_KEYS.iter().map(|k| format!("element:{k}")));
    req.extend(CONNECTION_KEYS.iter().map(|k| format!("conn:{k}")));
    req.extend(INLINE_KEYS.iter().map(|k| format!("inline:{k}")));
    req.extend(REVISION_KEYS.iter().map(|k| format!("rev:{k}")));
    req.extend(CHANGE_KEYS.iter().map(|k| format!("change:{k}")));
    req.extend(CUSTOM_KEYS.iter().map(|k| format!("custom:{k}")));
    req.extend(STYLE_KEYS.iter().map(|k| format!("style:{k}")));
    req.extend(LAYOUTS.iter().map(|v| format!("layout:{v}")));
    req.extend(ROW_MODES.iter().map(|v| format!("rows:{v}")));
    req.extend(SLIDE_MODES.iter().map(|v| format!("slide:{v}")));
    req.extend(ANCHORS.iter().map(|v| format!("anchor:{v}")));
    req.extend(LABEL_POSITIONS.iter().map(|v| format!("label_pos:{v}")));
    req.extend(ROTATIONS.iter().map(|v| format!("rotation:{v}")));
    req.extend(VALVE_KINDS.iter().map(|v| format!("valve_kind:{v}")));
    req.extend(UTILITY_POINTS.iter().map(|v| format!("utility_point:{v}")));
    req.push("mirror:true".into());
    req.push("mirror:false".into());

    let missing: Vec<String> = req.into_iter().filter(|k| !used.contains(k)).collect();
    assert!(missing.is_empty(), "uncovered options/elements: {missing:?}");
}

#[test]
fn malformed_inputs_return_errors_without_panicking() {
    let bad_specs = [
        // empty closed polyline in custom element
        (
            r#"{"custom_elements": [{"name": "x", "width": 2, "height": 2, "shapes": [{"type": "polyline", "points": [], "closed": true}]}], "elements": [{"id": "A", "type": "x"}], "connections": []}"#,
            "ValueError",
        ),
        // non-positive custom dimensions
        (
            r#"{"custom_elements": [{"name": "x", "width": 0, "height": 2, "shapes": []}], "elements": [], "connections": []}"#,
            "ValueError",
        ),
        // zero-radius ellipse
        (
            r#"{"custom_elements": [{"name": "x", "width": 2, "height": 2, "shapes": [{"type": "ellipse", "cx": 1, "cy": 1, "rx": 0, "ry": 1}]}], "elements": [], "connections": []}"#,
            "ValueError",
        ),
        // negative beds on column
        (
            r#"{"elements": [{"id": "C-1", "type": "column", "params": {"beds": -1}}], "connections": []}"#,
            "ValueError",
        ),
        // boolean version must not be accepted as 1
        (r#"{"version": true, "elements": [], "connections": []}"#, "ValueError"),
        // non-array elements
        (r#"{"elements": "bad", "connections": []}"#, "TypeError"),
        // non-object line_kinds
        (r#"{"line_kinds": [], "elements": [], "connections": []}"#, "TypeError"),
        // non-object element params
        (
            r#"{"elements": [{"id": "P-1", "type": "pump", "params": []}], "connections": []}"#,
            "TypeError",
        ),
    ];
    for (spec, want_kind) in bad_specs {
        let res = Flowsheet::from_json(spec).and_then(|fs| fs.build(4, true));
        let err = res.expect_err(&format!("expected error for {spec}"));
        assert_eq!(err.kind(), want_kind, "spec={spec}, got={err}");
    }
}

#[test]
fn auto_tee_selects_four_way_orientations_and_untangles_crossings() {
    let tee_ports = |d: &Diagram, id: &str| -> String {
        let p = d.placed.iter().find(|p| p.id == id).expect("tee placed");
        let mut keys: Vec<char> = p.geo.ports.keys().filter_map(|k| k.chars().next()).collect();
        keys.sort();
        keys.into_iter().collect()
    };

    // 1. arms="auto" with in/out chooses vertical + right branch (ens = nse).
    let text = std::fs::read_to_string(repo().join("tests/cases/elements/tee_auto.json")).unwrap();
    let d = Flowsheet::from_json(&text).unwrap().build(4, true).unwrap();
    assert!(d.warnings.is_empty());
    assert_eq!(d.crossings(), 0);
    assert_eq!(tee_ports(&d, "T-1"), "ens");

    // 2. Omitted arms with undirected `p` chooses downward branch (esw = wes).
    let text = std::fs::read_to_string(repo().join("tests/cases/elements/tee_auto_p.json")).unwrap();
    let d = Flowsheet::from_json(&text).unwrap().build(4, true).unwrap();
    assert!(d.warnings.is_empty());
    assert_eq!(d.crossings(), 0);
    assert_eq!(tee_ports(&d, "T-1"), "esw");

    // 3. Vertical stem + left branch (nsw) for pump discharge going up and left.
    let left_spec = r#"{
        "elements": [
            {"id": "LEFT", "type": "connector", "level": 1, "params": {"text": "LEFT", "point": "left"}},
            {"id": "P-1", "type": "pump", "level": 0},
            {"id": "T-1", "type": "tee", "level": 1, "params": {"arms": "auto"}},
            {"id": "UP", "type": "connector", "level": 2, "params": {"text": "UP"}}
        ],
        "connections": [
            {"from": "P-1.out", "to": "T-1.in"},
            {"from": "T-1.out", "to": "UP.tail"},
            {"from": "T-1.out", "to": "LEFT.tail", "recycle": true}
        ]
    }"#;
    let d_left = Flowsheet::from_json(left_spec).unwrap().build(4, true).unwrap();
    assert!(d_left.warnings.is_empty());
    assert_eq!(d_left.crossings(), 0);
    assert_eq!(tee_ports(&d_left, "T-1"), "nsw");

    // 4. Shared port 3-way split picks vertical main pipe (0 bends, 0 crossings).
    let text = std::fs::read_to_string(repo().join("tests/cases/topology/split_3.json")).unwrap();
    let d3 = Flowsheet::from_json(&text).unwrap().build(4, true).unwrap();
    assert!(d3.warnings.is_empty());
    assert_eq!(d3.crossings(), 0);
    assert_eq!(d3.bends(), 0);

    // 5. Same-level shared-port split avoids crossing by choosing downward branch.
    let text = std::fs::read_to_string(repo().join("tests/cases/topology/split_4way_untangle.json")).unwrap();
    let du = Flowsheet::from_json(&text).unwrap().build(4, true).unwrap();
    assert!(du.warnings.is_empty());
    assert_eq!(du.crossings(), 0);

    // 6. Order layout also optimizes arms="auto" tees: because P-1 and T-1 occupy
    // distinct columns in order mode, entering T-1.w (enw) saves a bend over T-1.s.
    let order_spec = r#"{
        "layout": "order",
        "elements": [
            {"id": "P-1", "type": "pump", "level": 0},
            {"id": "T-1", "type": "tee", "level": 1, "params": {"arms": "auto"}},
            {"id": "UP", "type": "connector", "level": 2, "params": {"text": "UP"}},
            {"id": "SIDE", "type": "connector", "level": 1, "params": {"text": "SIDE"}}
        ],
        "connections": [
            {"from": "P-1.out", "to": "T-1.in"},
            {"from": "T-1.out", "to": "UP.tail"},
            {"from": "T-1.out", "to": "SIDE.tail"}
        ]
    }"#;
    let d_ord = Flowsheet::from_json(order_spec).unwrap().build(4, true).unwrap();
    assert!(d_ord.warnings.is_empty());
    assert_eq!(d_ord.crossings(), 0);
    assert_eq!(tee_ports(&d_ord, "T-1"), "enw");
    assert_eq!(d_ord.bends(), 2);

    let order_down_spec = r#"{
        "layout": "order",
        "elements": [
            {"id": "FEED", "type": "connector", "level": 1, "params": {"text": "FEED"}},
            {"id": "T-1", "type": "tee", "level": 1, "params": {"arms": "auto"}},
            {"id": "DOWN", "type": "connector", "level": 0, "params": {"text": "DOWN"}},
            {"id": "SIDE", "type": "connector", "level": 1, "params": {"text": "SIDE"}}
        ],
        "connections": [
            {"from": "FEED.tip", "to": "T-1.in"},
            {"from": "T-1.out", "to": "DOWN.tail"},
            {"from": "T-1.out", "to": "SIDE.tail"}
        ]
    }"#;
    let d_ord_down = Flowsheet::from_json(order_down_spec).unwrap().build(4, true).unwrap();
    assert!(d_ord_down.warnings.is_empty());
    assert_eq!(d_ord_down.crossings(), 0);
    assert_eq!(tee_ports(&d_ord_down, "T-1"), "esw");
    assert_eq!(d_ord_down.bends(), 1);

    // 7. Unknown port on auto tee or undirected port on fixed-arms tee must error.
    let bad_auto = r#"{
        "elements": [
            {"id": "P-1", "type": "pump", "level": 0},
            {"id": "T-1", "type": "tee", "level": 1, "params": {"arms": "auto"}}
        ],
        "connections": [{"from": "P-1.out", "to": "T-1.bogus"}]
    }"#;
    let err = Flowsheet::from_json(bad_auto)
        .and_then(|fs| fs.build(4, true))
        .unwrap_err();
    assert_eq!(err.kind(), "KeyError");

    let bad_fixed = r#"{
        "elements": [
            {"id": "P-1", "type": "pump", "level": 0},
            {"id": "T-1", "type": "tee", "level": 1, "params": {"arms": "wen"}}
        ],
        "connections": [{"from": "P-1.out", "to": "T-1.in"}]
    }"#;
    let err = Flowsheet::from_json(bad_fixed)
        .and_then(|fs| fs.build(4, true))
        .unwrap_err();
    assert_eq!(err.kind(), "KeyError");
}
