//! Slide mode lays out, fits and draws every sheet exactly as the Python
//! tool's slide snapshots say (``tests/snapshots/slide`` of the repository).

use std::path::{Path, PathBuf};

use pfd::Flowsheet;
use pfd::slide::build_slide;
use serde_json::Value;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

/// First difference between two JSON values (numbers within 1e-6).
fn diff(a: &Value, b: &Value, at: &str) -> Option<String> {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
            ((x - y).abs() > 1.01e-6).then(|| format!("{at}: {x} != {y}"))
        }
        (Value::Array(x), Value::Array(y)) => {
            for (k, (p, q)) in x.iter().zip(y).enumerate() {
                if let Some(d) = diff(p, q, &format!("{at}[{k}]")) {
                    return Some(d);
                }
            }
            (x.len() != y.len()).then(|| format!("{at}: length {} != {}", x.len(), y.len()))
        }
        (Value::Object(x), Value::Object(y)) => {
            for (k, p) in x {
                match y.get(k) {
                    None => return Some(format!("{at}.{k}: missing in the snapshot")),
                    Some(q) => {
                        if let Some(d) = diff(p, q, &format!("{at}.{k}")) {
                            return Some(d);
                        }
                    }
                }
            }
            y.keys()
                .find(|k| !x.contains_key(*k))
                .map(|k| format!("{at}.{k}: missing in the Rust output"))
        }
        _ if a == b => None,
        _ => Some(format!("{at}: {a} != {b}")),
    }
}

#[test]
fn slides_match_the_python_snapshots() {
    let sheets = [
        ("slide_full", "tests/cases/layout/slide_full.json"),
        ("slide_half", "tests/cases/layout/slide_half.json"),
        ("feed_heating", "examples/feed_heating.json"),
        ("loading_station", "examples/loading_station.json"),
    ];
    let mut failed = Vec::new();
    for (name, spec) in sheets {
        let text = std::fs::read_to_string(repo().join(spec)).unwrap();
        let fs = Flowsheet::from_json(&text).unwrap();
        for mode in ["full", "half"] {
            let snap = repo().join(format!("tests/snapshots/slide/{name}_{mode}.json"));
            let want: Value = serde_json::from_str(&std::fs::read_to_string(&snap).unwrap()).unwrap();
            let got = build_slide(&fs, mode, None, "all", None, true, None)
                .unwrap()
                .snapshot();
            match diff(&got, &want, "") {
                None => eprintln!("ok   {name} {mode}"),
                Some(d) => {
                    eprintln!("FAIL {name} {mode}: {d}");
                    failed.push(format!("{name}_{mode}"));
                }
            }
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}

#[test]
fn slide_svg_is_sized_in_inches() {
    let text = std::fs::read_to_string(repo().join("tests/cases/layout/slide_full.json")).unwrap();
    let fs = Flowsheet::from_json(&text).unwrap();
    assert_eq!(fs.slide.as_deref(), Some("full"));
    let sl = build_slide(&fs, "half", None, "all", None, true, None).unwrap();
    let svg = pfd::svg::to_svg(&sl.scene);
    assert!(svg.contains(r#"width="6in" height="5.3in""#), "{}", &svg[..300]);
    let png = pfd::raster::to_png(&sl.scene).unwrap();
    assert_eq!(&png[1..4], b"PNG");
}
