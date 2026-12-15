//! Equipment tag placement avoids overlapping other equipment and other tags.

use pfd::Flowsheet;
use pfd::render::{Item, Seg, scene};
use pfd::style::Theme;

const PT_PER_UNIT: f64 = 36.0;

fn boxes_overlap(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> bool {
    a.0 <= b.2 && a.2 >= b.0 && a.1 <= b.3 && a.3 >= b.1
}

#[test]
fn tags_avoid_other_equipment_and_other_tags() {
    let spec = r#"{
      "custom_elements": [
        {
          "name": "small_filter",
          "width": 2,
          "height": 3,
          "shapes": [{"type": "rect", "x0": 0, "y0": 0, "x1": 2, "y1": 3}],
          "ports": {
            "in": {"side": "W", "offset": 2},
            "out": {"side": "E", "offset": 2}
          },
          "label_pos": "above"
        }
      ],
      "elements": [
        {"id": "IN", "type": "connector", "level": 1, "params": {"text": "IN"}},
        {"id": "TI-1", "type": "tee", "level": 1, "params": {"arms": "wne"}},
        {"id": "TI-2", "type": "tee", "level": 2, "params": {"arms": "sne"}},
        {"id": "F-1", "type": "small_filter", "level": 1},
        {"id": "F-2", "type": "small_filter", "level": 2},
        {"id": "F-3", "type": "small_filter", "level": 3},
        {"id": "TO-2", "type": "tee", "level": 2, "params": {"arms": "wns"}},
        {"id": "TO-3", "type": "tee", "level": 3, "params": {"arms": "wse"}},
        {"id": "OUT", "type": "connector", "level": 3, "params": {"text": "OUT"}}
      ],
      "connections": [
        {"from": "IN.tip", "to": "TI-1.w"},
        {"from": "TI-1.e", "to": "F-1.in"},
        {"from": "TI-1.n", "to": "TI-2.s"},
        {"from": "TI-2.e", "to": "F-2.in"},
        {"from": "TI-2.n", "to": "F-3.in"},
        {"from": "F-1.out", "to": "TO-2.s"},
        {"from": "F-2.out", "to": "TO-2.w"},
        {"from": "TO-2.n", "to": "TO-3.s"},
        {"from": "F-3.out", "to": "TO-3.w"},
        {"from": "TO-3.e", "to": "OUT.tail"}
      ]
    }"#;

    let fs = Flowsheet::from_json(spec).unwrap();
    let d = fs.build(1, true).unwrap();
    let theme = Theme::default();
    let sc = scene(&d, true, None, true, Some(theme.clone())).unwrap();
    let em = theme.fontsize / PT_PER_UNIT;

    let mut equip_boxes: Vec<(String, (f64, f64, f64, f64))> = Vec::new();
    for p in &d.placed {
        if p.id.starts_with("F-") {
            let (x0, y0, x1, y1) = p.bbox();
            equip_boxes.push((p.id.clone(), (x0 as f64, y0 as f64, x1 as f64, y1 as f64)));
        }
    }

    let mut tag_boxes: Vec<(String, (f64, f64, f64, f64))> = Vec::new();
    for g in &sc.groups {
        if g.kind != "equipment" || !g.id.starts_with("F-") {
            continue;
        }
        let mut found = None;
        for it in &g.items {
            if let Item::Seg(Seg::Text { xy: (x, y), text, .. }) = it
                && text == &g.id
            {
                let w = 0.62 * em * text.chars().count() as f64;
                found = Some((*x - w / 2.0, *y - 0.75 * em, *x + w / 2.0, *y + em / 2.0));
            }
        }
        tag_boxes.push((g.id.clone(), found.expect("missing equipment tag")));
    }

    assert_eq!(tag_boxes.len(), 3);
    for (tid, tbox) in &tag_boxes {
        for (eid, ebox) in &equip_boxes {
            if tid != eid {
                assert!(!boxes_overlap(*tbox, *ebox), "{tid} overlaps {eid}");
            }
        }
        for (tid2, tbox2) in &tag_boxes {
            if tid < tid2 {
                assert!(!boxes_overlap(*tbox, *tbox2), "{tid} overlaps {tid2}");
            }
        }
    }
}
