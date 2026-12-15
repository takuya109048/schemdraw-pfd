//! Slide mode lays out, fits and draws every sheet matching its snapshot
//! under ``tests/snapshots/slide``.

mod common;

use common::{diff, repo};
use pfd::Flowsheet;
use pfd::slide::build_slide;
use serde_json::Value;

#[test]
fn slides_match_the_python_snapshots() {
    let sheets = [
        ("slide_full", "tests/cases/layout/slide_full.json"),
        ("slide_half", "tests/cases/layout/slide_half.json"),
        ("feed_heating", "examples/feed_heating.json"),
        ("loading_station", "examples/loading_station.json"),
    ];
    let update = std::env::var("PFD_UPDATE_SNAPSHOTS").ok().as_deref() == Some("1");
    let mut failed = Vec::new();
    for (name, spec) in sheets {
        let text = std::fs::read_to_string(repo().join(spec)).unwrap();
        let fs = Flowsheet::from_json(&text).unwrap();
        for mode in ["full", "half"] {
            let snap = repo().join(format!("tests/snapshots/slide/{name}_{mode}.json"));
            let got = build_slide(&fs, mode, None, "all", None, true, None)
                .unwrap()
                .snapshot();
            if update {
                if let Some(parent) = snap.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(&snap, serde_json::to_string_pretty(&got).unwrap() + "\n").unwrap();
                continue;
            }
            let want: Value = serde_json::from_str(&std::fs::read_to_string(&snap).unwrap()).unwrap();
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
